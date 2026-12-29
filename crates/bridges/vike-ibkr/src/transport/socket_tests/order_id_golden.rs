//! The socket order-id golden (plan D's N5″-4, Phase 1): the wire words a scripted order life writes and reads.

use super::*;

// ---- the order-id golden (plan D's N5″-4, Phase 1) -------------------------------------------------------------------

/// The fields of `order` that differ from ibapi's default, in `Debug` form: the order `ibapi` is asked to write,
/// exactly, without its hundred defaults. Split at the top level's commas (no value pinned here holds a comma or a
/// bracket inside a string).
fn order_words(order: &Order) -> String {
    let fields = |o: &Order| {
        let debug = format!("{o:?}");
        let inner =
            debug.strip_prefix("Order { ").and_then(|d| d.strip_suffix(" }")).expect("an Order");
        let (mut out, mut depth, mut field) = (Vec::new(), 0, String::new());
        for c in inner.chars() {
            match c {
                '{' | '(' | '[' => depth += 1,
                '}' | ')' | ']' => depth -= 1,
                ',' if depth == 0 => {
                    out.push(std::mem::take(&mut field).trim().to_string());
                    continue;
                }
                _ => {}
            }
            field.push(c);
        }
        out.push(field.trim().to_string());
        out
    };
    let unset = fields(&Order::default());
    fields(order).into_iter().filter(|f| !unset.contains(f)).collect::<Vec<_>>().join(", ")
}

/// IB's `orderStatus` of our order `order_id`.
fn status(order_id: i32, status: OrderStatusKind, filled: f64, remaining: f64) -> OrderUpdate {
    OrderUpdate::OrderStatus(ibapi::orders::OrderStatus {
        order_id,
        client_id: 7,
        status,
        filled,
        remaining,
        average_fill_price: (filled > 0.0).then_some(151.0),
        ..ibapi::orders::OrderStatus::default()
    })
}

/// IB's `openOrder` echo of our order `order_id` holding these terms (what a modify is confirmed by).
fn echo(
    order_id: i32,
    order_ref: &str,
    qty: f64,
    order_type: &str,
    limit: Option<f64>,
    aux: Option<f64>,
) -> OrderUpdate {
    let OrderUpdate::OpenOrder(mut data) = *open_order(order_id, order_ref) else { unreachable!() };
    data.order.total_quantity = qty;
    data.order.order_type = wire_order_type(order_type);
    data.order.limit_price = limit;
    data.order.aux_price = aux;
    OrderUpdate::OpenOrder(data)
}

/// IB's `execDetails` of an AAPL fill of `order_ref`'s order `order_id`, by the API client `client_id`.
fn fill_of(
    order_id: i32,
    client_id: i32,
    order_ref: &str,
    exec_id: &str,
    side: ExecutionSide,
    shares: f64,
    price: f64,
) -> OrderUpdate {
    OrderUpdate::ExecutionData(ibapi::orders::ExecutionData {
        contract: Contract {
            symbol: "AAPL".into(),
            exchange: "SMART".into(),
            currency: "USD".into(),
            ..Contract::default()
        },
        execution: ibapi::orders::Execution {
            order_id,
            client_id,
            execution_id: exec_id.into(),
            order_ref: order_ref.into(),
            account: "DU1234567".into(),
            side,
            shares,
            price,
            ..ibapi::orders::Execution::default()
        },
        ..ibapi::orders::ExecutionData::default()
    })
}

/// IB's `commissionReport` of the fill `exec_id`.
fn commission_of(exec_id: &str, commission: f64) -> OrderUpdate {
    OrderUpdate::CommissionAndFeesReport(ibapi::orders::CommissionAndFeesReport {
        execution_id: exec_id.into(),
        commission_and_fees: commission,
        currency: "USD".into(),
        ..ibapi::orders::CommissionAndFeesReport::default()
    })
}

/// [`the_socket_order_id_golden`]'s golden. `> place N …`: the order id and the order (`order_words`) handed to
/// ibapi; `> cancel N`: the order id a cancel was written for; `< …`: a venue event.
const SOCKET_ORDER_ID_GOLDEN: &str = r#"
# learn: the open orders (ours, another client's under our id and ref, a hand-typed ref, TWS's own)
< OrderAccepted(OrderAccepted { order_client_id: "golden-rest", venue_order_id: Some("77"), timestamp: 0 })
# handover: the host teaches golden-rest; the executions replay (its fill, another client's)
< Fill(FillEvent { trade_id: TradeId("e-rest"), order_client_id: "golden-rest", venue: "ibkr", symbol: "AAPL", side: 1, last_qty: 3.0, last_price: 149.5, commission: 0.35, commission_asset: Some("USD"), liquidity_side: Unknown, timestamp: <ms>, mark_price: None, position_side: Both })
< OrderPartiallyFilled(OrderPartiallyFilled { order_client_id: "golden-rest", fill: FillEvent { trade_id: TradeId("e-rest"), order_client_id: "golden-rest", venue: "ibkr", symbol: "AAPL", side: 1, last_qty: 3.0, last_price: 149.5, commission: 0.35, commission_asset: Some("USD"), liquidity_side: Unknown, timestamp: <ms>, mark_price: None, position_side: Both }, timestamp: <ms> })
# submit golden-1: a limit buy of 10 AAPL at 150; IB says Submitted
> place 101 total_quantity: 10.0, order_type: Some(Limit), limit_price: Some(150.0), tif: GoodTillCanceled, order_ref: "golden-1", account: "DU1234567"
< OrderSubmitted(OrderSubmitted { order_client_id: "golden-1", timestamp: 0 })
< OrderAccepted(OrderAccepted { order_client_id: "golden-1", venue_order_id: Some("101"), timestamp: 0 })
# modify golden-1: the price to 151; IB echoes the order
> place 101 total_quantity: 10.0, order_type: Some(Limit), limit_price: Some(151.0), tif: GoodTillCanceled, order_ref: "golden-1", account: "DU1234567"
< OrderModified(OrderModified { order_client_id: "golden-1", venue_order_id: Some("101"), new_qty: Some(10.0), new_price: Some(151.0), new_trigger_price: None, timestamp: <ms> })
# a fill of golden-1: 4 at 151 (execDetails, orderStatus, commissionReport)
< Fill(FillEvent { trade_id: TradeId("e-1"), order_client_id: "golden-1", venue: "ibkr", symbol: "AAPL", side: 1, last_qty: 4.0, last_price: 151.0, commission: 1.0, commission_asset: Some("USD"), liquidity_side: Unknown, timestamp: <ms>, mark_price: None, position_side: Both })
< OrderPartiallyFilled(OrderPartiallyFilled { order_client_id: "golden-1", fill: FillEvent { trade_id: TradeId("e-1"), order_client_id: "golden-1", venue: "ibkr", symbol: "AAPL", side: 1, last_qty: 4.0, last_price: 151.0, commission: 1.0, commission_asset: Some("USD"), liquidity_side: Unknown, timestamp: <ms>, mark_price: None, position_side: Both }, timestamp: <ms> })
# another API client's status and fill under golden-1's id: dropped
# submit golden-2: a stop-limit sell of 5 AAPL, limit 140, trigger 141; IB says PreSubmitted
> place 102 action: Sell, total_quantity: 5.0, order_type: Some(StopLimit), limit_price: Some(140.0), aux_price: Some(141.0), tif: GoodTillCanceled, order_ref: "golden-2", account: "DU1234567"
< OrderSubmitted(OrderSubmitted { order_client_id: "golden-2", timestamp: 0 })
< OrderAccepted(OrderAccepted { order_client_id: "golden-2", venue_order_id: Some("102"), timestamp: 0 })
# trigger modify golden-2: the trigger to 142; IB echoes the order
> place 102 action: Sell, total_quantity: 5.0, order_type: Some(StopLimit), limit_price: Some(140.0), aux_price: Some(142.0), tif: GoodTillCanceled, order_ref: "golden-2", account: "DU1234567"
< OrderModified(OrderModified { order_client_id: "golden-2", venue_order_id: Some("102"), new_qty: Some(5.0), new_price: Some(140.0), new_trigger_price: Some(142.0), timestamp: <ms> })
# cancel golden-1; IB says Cancelled
> cancel 101
< OrderCanceled(OrderCanceled { order_client_id: "golden-1", timestamp: 0, error: None, cause: Venue, filled_qty: None })
# cancel golden-rest (learned, then taught); IB says Cancelled
> cancel 77
< OrderCanceled(OrderCanceled { order_client_id: "golden-rest", timestamp: 0, error: None, cause: Venue, filled_qty: None })
# submit golden-3: a limit buy of 1 AAPL at 1; IB refuses it by its id (201)
> place 103 total_quantity: 1.0, order_type: Some(Limit), limit_price: Some(1.0), tif: GoodTillCanceled, order_ref: "golden-3", account: "DU1234567"
< OrderSubmitted(OrderSubmitted { order_client_id: "golden-3", timestamp: 0 })
< OrderRejected(OrderRejected { order_client_id: "golden-3", timestamp: 0, cause: None, error: Some(ErrorCode { id: ErrorId(<ms>), params: [Text("[201] Order rejected - reason: golden")] }) })
# cancel golden-2; IB says Cancelled
> cancel 102
< OrderCanceled(OrderCanceled { order_client_id: "golden-2", timestamp: 0, error: None, cause: Venue, filled_qty: None })
"#;

/// **THE ORDER-ID GOLDEN OF THE SOCKET BACKEND** (plan D's N5″-4, Phase 1): the real exec loop over the real socket
/// transport and a session double, every request that carries an order id (a submit's and a modify's `orderRef`
/// beside the numeric id, a trigger modify, a cancel by the numeric id) and every inbound that names one (the
/// learning's open orders of ours, of another API client, a hand-typed ref and TWS's own; the executions replay;
/// `orderStatus` by the numeric id; `execDetails` by `orderReference`; an `openOrder` echo; another client's status
/// and fill under our id; IB's refusal notice). Pinned as ONE transcript (`crate::golden`): the keyed rework must
/// leave it as it is.
#[test]
fn the_socket_order_id_golden() {
    use vike_bridge_core::execution_drive::limit;
    use vike_execution::{ExecutionClient, RestoredOrder, event_channel};
    use vike_model::{OrderCancelIntent, OrderRequest, OrderType, Venue};
    use vike_order_sessions::test_support::{key, table};

    let session = Arc::new(FakeSession::new(Ok(101)));
    let (feed_tx, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let (open_orders_end, handle) = snapshot();
    *session.open_orders.lock().unwrap() = Some(Ok(handle));
    let (executions_end, handle) = snapshot();
    *session.executions.lock().unwrap() = Some(Ok(handle));
    let (events, mut rx) = event_channel(256);
    let mut client = crate::client_for_test(events, Box::new(start(Arc::clone(&session))));
    let mut t = crate::golden::Transcript::new(SOCKET_ORDER_ID_GOLDEN);
    let update = |u: OrderUpdate| feed_tx.send(Feed::Update(Box::new(u))).unwrap();
    let wait_for = |what: &str, done: &dyn Fn(&Calls) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(&session.calls.lock().unwrap()) {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let placed = |n: usize| {
        let calls = session.calls.lock().unwrap();
        let (order_id, order) = &calls.submitted[n];
        format!("place {order_id} {}", order_words(order))
    };
    let cancelled = |n: usize| format!("cancel {}", session.calls.lock().unwrap().cancelled[n]);

    t.step("learn: the open orders (ours, another client's under our id and ref, a hand-typed ref, TWS's own)");
    wait_for("the open orders asked for", &|c: &Calls| c.open_order_requests == 1);
    update(*open_order(77, "golden-rest"));
    let OrderUpdate::OpenOrder(mut theirs) = *open_order(77, "golden-rest") else { unreachable!() };
    theirs.order.client_id = 9;
    update(OrderUpdate::OpenOrder(theirs));
    update(*open_order(78, "my hedge"));
    let OrderUpdate::OpenOrder(mut manual) = *open_order(0, "") else { unreachable!() };
    manual.order.client_id = 0;
    update(OrderUpdate::OpenOrder(manual));
    open_orders_end.send(true).unwrap();
    t.heard(|| rx.try_recv().ok());

    t.step("handover: the host teaches golden-rest; the executions replay (its fill, another client's)");
    client.adopt_restored(&[RestoredOrder::new(key("golden-rest"), "AAPL")], &table());
    wait_for("the executions asked for", &|c: &Calls| c.executions_for == [7]);
    // ibapi 6 delivers the reply on the request's own subscription, not the order-update stream.
    session.replay(fill_of(77, 7, "golden-rest", "e-rest", ExecutionSide::Bought, 3.0, 149.5));
    session.replay(commission_of("e-rest", 0.35));
    session.replay(fill_of(77, 9, "golden-rest", "e-theirs", ExecutionSide::Bought, 1.0, 149.0));
    executions_end.send(true).unwrap();
    t.heard(|| rx.try_recv().ok());

    t.step("submit golden-1: a limit buy of 10 AAPL at 150; IB says Submitted");
    let golden_1 = limit(Venue::Ibkr, "golden-1", "AAPL", 10.0, 150.0);
    client.submit(&golden_1, &table()).unwrap();
    wait_for("golden-1 placed", &|c: &Calls| c.submitted.len() == 1);
    t.wrote(&placed(0));
    update(status(101, OrderStatusKind::Submitted, 0.0, 10.0));
    t.heard(|| rx.try_recv().ok());

    t.step("modify golden-1: the price to 151; IB echoes the order");
    client.modify(&golden_1, &table(), None, Some(151.0)).unwrap();
    wait_for("golden-1 re-placed", &|c: &Calls| c.submitted.len() == 2);
    t.wrote(&placed(1));
    update(echo(101, "golden-1", 10.0, "LMT", Some(151.0), None));
    t.heard(|| rx.try_recv().ok());

    t.step("a fill of golden-1: 4 at 151 (execDetails, orderStatus, commissionReport)");
    update(fill_of(101, 7, "golden-1", "e-1", ExecutionSide::Bought, 4.0, 151.0));
    update(status(101, OrderStatusKind::Submitted, 4.0, 6.0));
    update(commission_of("e-1", 1.0));
    t.heard(|| rx.try_recv().ok());

    t.step("another API client's status and fill under golden-1's id: dropped");
    update(status_of(101, 3));
    update(fill_of(101, 3, "theirs", "e-theirs-2", ExecutionSide::Sold, 2.0, 151.0));
    t.heard(|| rx.try_recv().ok());

    t.step("submit golden-2: a stop-limit sell of 5 AAPL, limit 140, trigger 141; IB says PreSubmitted");
    let golden_2 = OrderRequest {
        side: -1,
        order_type: OrderType::StopLimit,
        trigger_price: Some(141.0),
        ..limit(Venue::Ibkr, "golden-2", "AAPL", 5.0, 140.0)
    };
    client.submit(&golden_2, &table()).unwrap();
    wait_for("golden-2 placed", &|c: &Calls| c.submitted.len() == 3);
    t.wrote(&placed(2));
    update(status(102, OrderStatusKind::PreSubmitted, 0.0, 5.0));
    t.heard(|| rx.try_recv().ok());

    t.step("trigger modify golden-2: the trigger to 142; IB echoes the order");
    client
        .modify_trigger(&golden_2, &table(), None, None, 142.0)
        .expect("ibkr declares the trigger modify");
    wait_for("golden-2 re-placed", &|c: &Calls| c.submitted.len() == 4);
    t.wrote(&placed(3));
    update(echo(102, "golden-2", 5.0, "STP LMT", Some(140.0), Some(142.0)));
    t.heard(|| rx.try_recv().ok());

    t.step("cancel golden-1; IB says Cancelled");
    client.cancel(key("golden-1"), &table(), OrderCancelIntent::Unspecified).unwrap();
    wait_for("golden-1's cancel written", &|c: &Calls| c.cancelled.len() == 1);
    t.wrote(&cancelled(0));
    update(status(101, OrderStatusKind::Cancelled, 4.0, 6.0));
    t.heard(|| rx.try_recv().ok());

    t.step("cancel golden-rest (learned, then taught); IB says Cancelled");
    client.cancel(key("golden-rest"), &table(), OrderCancelIntent::Unspecified).unwrap();
    wait_for("golden-rest's cancel written", &|c: &Calls| c.cancelled.len() == 2);
    t.wrote(&cancelled(1));
    update(status(77, OrderStatusKind::Cancelled, 3.0, 7.0));
    t.heard(|| rx.try_recv().ok());

    t.step("submit golden-3: a limit buy of 1 AAPL at 1; IB refuses it by its id (201)");
    client.submit(&limit(Venue::Ibkr, "golden-3", "AAPL", 1.0, 1.0), &table()).unwrap();
    wait_for("golden-3 placed", &|c: &Calls| c.submitted.len() == 5);
    t.wrote(&placed(4));
    feed_tx.send(Feed::Notice(notice(Some(103), 201, "Order rejected - reason: golden"))).unwrap();
    update(status(103, OrderStatusKind::Cancelled, 0.0, 1.0));
    t.heard(|| rx.try_recv().ok());

    t.step("cancel golden-2; IB says Cancelled");
    client.cancel(key("golden-2"), &table(), OrderCancelIntent::Unspecified).unwrap();
    wait_for("golden-2's cancel written", &|c: &Calls| c.cancelled.len() == 3);
    t.wrote(&cancelled(2));
    update(status(102, OrderStatusKind::Cancelled, 0.0, 5.0));
    t.heard(|| rx.try_recv().ok());

    client.detach();
    t.check();
}
