//! The socket backend over a DOUBLE of the ibapi session ([`IbkrApiSession`]): the production connect sequence
//! (`IbkrTransportSocket::start`), the pump and the snapshot end markers, with no gateway. What these cannot
//! show is ibapi itself — that is the attended run against a real gateway.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_order_sessions::OrderSessions;

use ibapi::orders::{OrderData, OrderState, OrderStatusKind};

use super::pump::translate;
use super::session::{classify, polled_notice, wait_for_end};
use super::*;
use crate::transport::OwnOrders;

enum Feed {
    Update(Box<OrderUpdate>),
    Notice(ibapi::notices::Notice),
    Fail(String),
    Close,
}

/// An order-update stream the test feeds; each item takes `delay` to deliver (a pump busier than the
/// test, so an end marker can be ready while rows are still queued).
struct FakeUpdates {
    rx: Receiver<Feed>,
    delay: Duration,
}

impl Updates for FakeUpdates {
    fn poll(&mut self, within: Duration) -> Polled {
        match self.rx.recv_timeout(within) {
            Ok(Feed::Update(u)) => {
                std::thread::sleep(self.delay);
                Polled::Update(u)
            }
            // The production decoder of a notice, as `UpdatesSocket::poll` calls it.
            Ok(Feed::Notice(n)) => polled_notice(n),
            Ok(Feed::Fail(e)) => Polled::Failed(e),
            Ok(Feed::Close) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Polled::Closed
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Polled::Idle,
        }
    }
}

/// A snapshot the test ends by sending on the channel (`true` = the venue ended it).
struct FakeHandle(Receiver<bool>);

impl SnapshotHandle for FakeHandle {
    fn wait(self: Box<Self>, within: Duration) -> bool {
        self.0.recv_timeout(within).unwrap_or(false)
    }
}

#[derive(Default)]
struct Calls {
    executions_for: Vec<i32>,
    open_order_requests: u32,
    /// Every `(order id, order)` the transport handed the session: what `ibapi` is asked to send.
    submitted: Vec<(i32, Order)>,
    /// Every order id a cancel was written for.
    cancelled: Vec<i32>,
    /// Every contract a contract id was asked for (a price condition's lookup), by symbol.
    contract_ids_for: Vec<String>,
    /// Every contract a lot was asked for (an iceberg's display check), by symbol.
    lots_for: Vec<String>,
    held_reads: u32,
}

struct FakeSession {
    next_valid: Result<i32, String>,
    local: i32,
    updates: Mutex<Option<Box<dyn Updates>>>,
    open_orders: Mutex<Option<Result<Box<dyn SnapshotHandle>, String>>>,
    executions: Mutex<Option<Result<Box<dyn SnapshotHandle>, String>>>,
    /// The rows sink of the last executions request: where ibapi 6 delivers that request's reply rows.
    execution_rows: Mutex<Box<dyn FnMut(OrderUpdate) + Send>>,
    calls: Mutex<Calls>,
    /// A position read blocks until this says so (a gateway that does not answer), once.
    held_blocks: Mutex<Option<Receiver<()>>>,
    /// What a cancel's write answers: `Some` = the session could not write it.
    cancel_fails: Mutex<Option<String>>,
    /// What a submit's write answers: `Some` = the session could not write it.
    submit_fails: Mutex<Option<String>>,
}

impl FakeSession {
    fn new(next_valid: Result<i32, String>) -> Self {
        Self {
            next_valid,
            local: 101,
            updates: Mutex::new(None),
            open_orders: Mutex::new(None),
            executions: Mutex::new(None),
            execution_rows: Mutex::new(Box::new(|_| panic!("no executions request is open"))),
            calls: Mutex::new(Calls::default()),
            held_blocks: Mutex::new(None),
            cancel_fails: Mutex::new(None),
            submit_fails: Mutex::new(None),
        }
    }

    /// One reply row of the open executions request, where ibapi 6 delivers it: on the request's own subscription,
    /// never on the order-update stream.
    fn replay(&self, row: OrderUpdate) {
        let mut rows = self.execution_rows.lock().unwrap();
        (*rows)(row);
    }
}

impl IbkrApiSession for FakeSession {
    fn local_next_order_id(&self) -> i32 {
        self.local
    }
    fn next_valid_order_id(&self) -> Result<i32, String> {
        self.next_valid.clone()
    }
    fn submit_order(&self, order_id: i32, _: &Contract, order: &Order) -> Result<(), String> {
        self.calls.lock().unwrap().submitted.push((order_id, order.clone()));
        self.submit_fails.lock().unwrap().clone().map_or(Ok(()), Err)
    }
    fn cancel_order(&self, order_id: i32) -> Result<(), String> {
        self.calls.lock().unwrap().cancelled.push(order_id);
        self.cancel_fails.lock().unwrap().clone().map_or(Ok(()), Err)
    }
    fn all_open_orders(&self) -> Result<Box<dyn SnapshotHandle>, String> {
        self.calls.lock().unwrap().open_order_requests += 1;
        self.open_orders.lock().unwrap().take().unwrap_or_else(|| Err("not scripted".into()))
    }
    fn executions(
        &self,
        client_id: i32,
        rows: Box<dyn FnMut(OrderUpdate) + Send>,
    ) -> Result<Box<dyn SnapshotHandle>, String> {
        // The sink first: a test that saw the request counted may replay at once.
        *self.execution_rows.lock().unwrap() = rows;
        self.calls.lock().unwrap().executions_for.push(client_id);
        self.executions.lock().unwrap().take().unwrap_or_else(|| Err("not scripted".into()))
    }
    fn order_updates(&self) -> Result<Box<dyn Updates>, String> {
        self.updates.lock().unwrap().take().ok_or_else(|| "no stream".to_string())
    }
    fn held_position(&self, contract: &Contract, account: &str) -> Result<f64, String> {
        assert_eq!(contract.symbol.to_string(), "AAPL");
        assert_eq!(account, "DU1234567");
        self.calls.lock().unwrap().held_reads += 1;
        let blocked = self.held_blocks.lock().unwrap().take();
        if let Some(blocked) = blocked {
            let _ = blocked.recv();
        }
        Ok(12.5)
    }
    /// AAPL is 265598 (IB's own example id); any other name has none.
    fn contract_id(&self, contract: &Contract) -> Result<i32, String> {
        let symbol = contract.symbol.to_string();
        self.calls.lock().unwrap().contract_ids_for.push(symbol.clone());
        if symbol == "AAPL" { Ok(265_598) } else { Err(format!("no contract named {symbol}")) }
    }
    /// AAPL's lot is 100 (ibapi's US-stock fixture), EUR's details state none, any other name cannot be read.
    fn lot_size(&self, contract: &Contract) -> Result<Option<f64>, String> {
        let symbol = contract.symbol.to_string();
        self.calls.lock().unwrap().lots_for.push(symbol.clone());
        match symbol.as_str() {
            // What IB answered for AAPL on paper 2026-11-09: its Regulation NMS round lot (a stock above $250).
            "AAPL" => Ok(Some(40.0)),
            "EUR" => Ok(None),
            _ => Err(format!("no contract named {symbol}")),
        }
    }
}

/// The exec client's position read is the session's, for the configured account and the contract the exec places.
#[test]
fn a_close_that_waited_reads_the_position_through_the_session() {
    let session = Arc::new(FakeSession::new(Ok(101)));
    let (_stream_open, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let mut transport = start(session);
    let contract =
        crate::instrument::contract::parse_simplified("AAPL.SMART.USD").expect("one contract");
    assert_eq!(transport.held_position(&contract), Ok(12.5));
}

/// **A read the gateway has not answered gets no second one on top**: the retry costs the exec thread nothing and writes
/// nothing to a socket that did not answer, and ibapi cannot hand the second read the first one's rows and end marker
/// (every live `positions()` subscription gets every frame). The answer is taken again once the first has come back.
#[test]
fn a_position_read_that_has_not_come_back_gets_no_second_request() {
    let session = Arc::new(FakeSession::new(Ok(101)));
    let (_stream_open, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let (answer, blocked) = channel();
    *session.held_blocks.lock().unwrap() = Some(blocked);
    let mut transport = start(Arc::clone(&session));
    transport.held_read_wait = Duration::from_millis(30);
    let contract =
        crate::instrument::contract::parse_simplified("AAPL.SMART.USD").expect("one contract");
    assert!(transport.held_position(&contract).is_err(), "no answer in time");
    // A minute's read from here on: a call that waited at all cannot pass for a box that was slow to run it.
    transport.held_read_wait = Duration::from_secs(60);
    let began = Instant::now();
    let why = transport.held_position(&contract).unwrap_err();
    assert!(why.contains("has not come back"), "{why}");
    assert!(began.elapsed() < Duration::from_secs(5), "it waits for nothing");
    assert_eq!(session.calls.lock().unwrap().held_reads, 1, "and asks nothing");
    answer.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut read = transport.held_position(&contract);
    while read.is_err() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
        read = transport.held_position(&contract);
    }
    assert_eq!(read, Ok(12.5));
}

fn feed(delay: Duration) -> (Sender<Feed>, Box<dyn Updates>) {
    let (tx, rx) = channel();
    (tx, Box::new(FakeUpdates { rx, delay }))
}

fn snapshot() -> (Sender<bool>, Box<dyn SnapshotHandle>) {
    let (tx, rx) = channel();
    (tx, Box::new(FakeHandle(rx)))
}

fn open_order(order_id: i32, order_ref: &str) -> Box<OrderUpdate> {
    Box::new(OrderUpdate::OpenOrder(OrderData {
        order: Order {
            order_id,
            client_id: 7,
            account: "DU1234567".into(),
            order_ref: order_ref.into(),
            total_quantity: 10.0,
            ..Order::default()
        },
        order_state: OrderState { status: OrderStatusKind::Submitted, ..OrderState::default() },
        ..OrderData::default()
    }))
}

fn start(session: Arc<FakeSession>) -> IbkrTransportSocket {
    IbkrTransportSocket::start(session, 7, "DU1234567").expect("the transport starts")
}

fn next(t: &mut IbkrTransportSocket) -> IbkrInbound {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Some(i) = t.next_recv(Duration::from_millis(20)) {
            return i;
        }
    }
    panic!("no inbound within 3s");
}

/// **The production connect call site.** `IbkrTransportSocket::start` is what `connect` runs after the
/// ibapi handshake: the seed it queues is what makes the exec loop learn the venue. A revert to the old
/// two-item seed fails here, which the tests of `socket_connect_seed` alone could not catch.
#[test]
fn the_connect_sequence_queues_ibkr_next_valid_id_the_readiness_and_the_order_to_learn_the_venue() {
    let session = Arc::new(FakeSession::new(Ok(4242)));
    let (_feed, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let mut t = start(session);
    assert!(matches!(next(&mut t), IbkrInbound::NextValidId(4242)));
    assert!(matches!(next(&mut t), IbkrInbound::AccountsReady));
    assert!(matches!(next(&mut t), IbkrInbound::Connected), "the third item makes the loop learn");
}

#[test]
fn an_unreadable_next_valid_id_falls_back_to_the_local_floor() {
    let session = Arc::new(FakeSession::new(Err("timeout".into())));
    let (_feed, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let mut t = start(session);
    assert!(matches!(next(&mut t), IbkrInbound::NextValidId(101)));
}

#[test]
fn the_transport_says_whose_orders_are_its_own() {
    let session = Arc::new(FakeSession::new(Ok(1)));
    let (_feed, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let t = start(session);
    assert_eq!(
        t.ownership(),
        Some(OwnOrders { client_id: 7, account: "DU1234567".to_string() }),
        "the client id and the account it was started with"
    );
}

/// An `openOrder` is translated with the identity of its owner and its quantity: the exec loop needs
/// both to tell an order of this client from a stranger's and to seed the order's fill tracking.
#[test]
fn an_open_order_row_carries_its_owner_its_account_its_quantity_and_its_status() {
    let Some(IbkrInbound::VenueOrder(row)) =
        translate(*open_order(55, "order-client-id-1"), &own())
    else {
        panic!("an OpenOrder translates to a VenueOrder row");
    };
    assert_eq!(row.order_id, 55);
    assert_eq!(row.order_ref, "order-client-id-1");
    assert_eq!(row.client_id, 7);
    assert_eq!(row.account, "DU1234567");
    assert_eq!(row.total_qty, 10.0);
    assert_eq!(row.status, "Submitted");
}

fn notice(request_id: Option<i32>, code: i32, message: &str) -> ibapi::notices::Notice {
    ibapi::notices::Notice {
        request_id,
        code,
        message: message.into(),
        error_time: None,
        advanced_order_reject_json: None,
    }
}

/// **IB's notice reaches the mapper naming its order, in IB's words.** ibapi 5's order-update `Notice` carries the order as
/// `request_id`, and the pump used to drop it: the 201 IB sent an ACCEPTED iceberg on paper (2026-11-09) reached the mapper
/// id-less and was logged "unroutable" without its text. A notice that names no order still reads 0.
#[test]
fn a_notice_carries_the_order_it_names_and_ibs_own_words() {
    let session = Arc::new(FakeSession::new(Ok(1)));
    let (feed_tx, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let mut t = start(session);
    for _ in 0..3 {
        next(&mut t); // the seed
    }
    feed_tx
        .send(Feed::Notice(notice(Some(101), 201, "Order rejected - reason: scripted")))
        .unwrap();
    feed_tx.send(Feed::Notice(notice(None, 2104, "Market data farm connection is OK"))).unwrap();
    let IbkrInbound::Error { code, order_id, msg } = next(&mut t) else {
        panic!("expected the refusal");
    };
    assert_eq!((code, order_id), (201, 101));
    assert_eq!(msg, "[201] Order rejected - reason: scripted", "the code and IB's text");
    assert!(matches!(next(&mut t), IbkrInbound::Error { code: 2104, order_id: 0, .. }));
}

/// **An order kind with no limit reads no limit**, whatever IB echoes as its `lmtPrice` (an `MIT` modify reported
/// `OrderModified { price: Some(0.0) }`, paper 2026-11-09): the modify's echo is matched and reported with `None`. A
/// limit kind keeps its price.
#[test]
fn an_unset_limit_price_of_a_kind_with_no_limit_is_none_in_the_modify_echo() {
    let row = |order_type: &str, limit: f64| {
        let mut od = *open_order(55, "order-client-id-1");
        let OrderUpdate::OpenOrder(data) = &mut od else { unreachable!() };
        data.order.order_type = wire_order_type(order_type);
        data.order.limit_price = Some(limit);
        data.order.aux_price = Some(180.0);
        let Some(IbkrInbound::VenueOrder(row)) = translate(od, &own()) else {
            panic!("an OpenOrder translates to a VenueOrder row");
        };
        row
    };
    for kind in ["MKT", "MOC", "STP", "MIT", "TRAIL", "PEG BEST", "PEG MID", "PEG MKT", "REL"] {
        assert_eq!(row(kind, 0.0).limit_price, None, "{kind}");
    }
    for kind in ["LMT", "LOC", "STP LMT", "LIT", "MTL", "TRAIL LIMIT"] {
        assert_eq!(row(kind, 181.0).limit_price, Some(181.0), "{kind}");
    }
    // The MIT's size modify (10 -> 12, no limit) confirmed by IB's echo: no price.
    let sessions = std::sync::Arc::<OrderSessions>::default();
    let key = sessions.parse("order-client-id-1");
    let mut modifies = crate::execution::modify::PendingModifies::new(sessions);
    let pending =
        crate::execution::modify::PendingModify::new(55, (10.0, None), (12.0, None), false);
    assert!(modifies.note(key, pending).is_none());
    let mut echo = row("MIT", 0.0);
    echo.total_qty = 12.0;
    match modifies.on_row(key, &echo) {
        Some(vike_model::events::Event::OrderModified(m)) => {
            assert_eq!((m.new_qty, m.new_price), (Some(12.0), None));
        }
        other => panic!("expected OrderModified, got {other:?}"),
    }
}

/// The end of a snapshot travels a different queue than its rows. It is released into the channel by
/// the pump, behind every row that was already on the stream, even when the request ended while the
/// pump was still working through them.
#[test]
fn the_end_of_a_snapshot_is_released_behind_every_row_of_it() {
    let session = Arc::new(FakeSession::new(Ok(1)));
    let (feed_tx, updates) = feed(Duration::from_millis(40)); // a slow pump
    *session.updates.lock().unwrap() = Some(updates);
    let (end_tx, handle) = snapshot();
    *session.open_orders.lock().unwrap() = Some(Ok(handle));
    let mut t = start(session);
    for _ in 0..3 {
        next(&mut t); // the seed
    }
    for id in [11, 12, 13] {
        feed_tx.send(Feed::Update(open_order(id, &format!("order-client-id-{id}")))).unwrap();
    }
    t.request_open_orders();
    end_tx.send(true).unwrap(); // the venue ended it while the pump is still on row 1 or 2

    let mut order = Vec::new();
    for _ in 0..4 {
        order.push(match next(&mut t) {
            IbkrInbound::VenueOrder(r) => format!("row {}", r.order_id),
            IbkrInbound::SnapshotEnd { snapshot: SnapshotRequest::OpenOrders, complete: true } => {
                "end".to_string()
            }
            _ => "other".to_string(),
        });
    }
    assert_eq!(order, ["row 11", "row 12", "row 13", "end"], "the marker comes last");
}

/// A request that cannot even be written is an incomplete snapshot, said at once.
#[test]
fn a_request_that_cannot_be_written_is_an_incomplete_snapshot() {
    let session = Arc::new(FakeSession::new(Ok(1)));
    let (_feed, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    *session.open_orders.lock().unwrap() = Some(Err("connection reset".into()));
    let mut t = start(session);
    for _ in 0..3 {
        next(&mut t);
    }
    t.request_open_orders();
    assert!(matches!(
        next(&mut t),
        IbkrInbound::SnapshotEnd { snapshot: SnapshotRequest::OpenOrders, complete: false }
    ));
}

/// A request the venue never ends is reported incomplete after its bound, not waited on for ever.
#[test]
fn a_request_the_venue_never_ends_is_reported_incomplete_after_its_bound() {
    let session = Arc::new(FakeSession::new(Ok(1)));
    let (_feed, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let (_never, handle) = snapshot();
    *session.executions.lock().unwrap() = Some(Ok(handle));
    let mut t = start(session);
    for _ in 0..3 {
        next(&mut t);
    }
    t.snapshot_deadline = Duration::from_millis(150);
    t.request_executions();
    assert!(matches!(
        next(&mut t),
        IbkrInbound::SnapshotEnd { snapshot: SnapshotRequest::Executions, complete: false }
    ));
}

#[test]
fn the_executions_request_is_scoped_to_this_client_id() {
    let session = Arc::new(FakeSession::new(Ok(1)));
    let (_feed, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let (end_tx, handle) = snapshot();
    *session.executions.lock().unwrap() = Some(Ok(handle));
    let mut t = start(Arc::clone(&session));
    t.request_executions();
    end_tx.send(true).unwrap();
    assert_eq!(session.calls.lock().unwrap().executions_for, vec![7]);
}

/// **ibapi 6 delivers an executions reply on the request's own subscription**, never on the order-update stream (5.x
/// copied it there), so the request forwards it: each fill and commission reaches the inbound channel through the stream's
/// own `translate` (another client's fill dropped as on the stream) and AHEAD of the request's end, which the connect-time
/// learning and the commission recovery read as "the replay is over".
#[test]
fn an_executions_reply_reaches_the_channel_ahead_of_its_end() {
    let session = Arc::new(FakeSession::new(Ok(1)));
    let (_feed, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let (end_tx, handle) = snapshot();
    *session.executions.lock().unwrap() = Some(Ok(handle));
    let mut t = start(Arc::clone(&session));
    for _ in 0..3 {
        next(&mut t); // the seed
    }
    t.request_executions();
    session.replay(execution_of(101, 7, "order-client-id-1"));
    session.replay(execution_of(101, 3, "theirs"));
    session.replay(OrderUpdate::CommissionAndFeesReport(ibapi::orders::CommissionAndFeesReport {
        execution_id: "e1".into(),
        commission_and_fees: 1.25,
        currency: "USD".into(),
        ..ibapi::orders::CommissionAndFeesReport::default()
    }));
    end_tx.send(true).unwrap();
    let IbkrInbound::ExecutionDetails(fill) = next(&mut t) else { panic!("our fill first") };
    assert_eq!(
        (fill.order_id, fill.order_ref.as_str(), fill.client_id),
        (101, "order-client-id-1", 7)
    );
    let IbkrInbound::Commission(fee) = next(&mut t) else { panic!("then its commission") };
    assert_eq!((fee.exec_id.as_str(), fee.commission, fee.currency.as_str()), ("e1", 1.25, "USD"));
    assert!(matches!(
        next(&mut t),
        IbkrInbound::SnapshotEnd { snapshot: SnapshotRequest::Executions, complete: true }
    ));
}

/// A terminal error on the stream is `StreamDead` once, and the pump ends.
#[test]
fn a_terminal_stream_error_is_a_stream_death_and_ends_the_pump() {
    let session = Arc::new(FakeSession::new(Ok(1)));
    let (feed_tx, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let mut t = start(session);
    for _ in 0..3 {
        next(&mut t);
    }
    feed_tx.send(Feed::Fail("connection reset by peer".into())).unwrap();
    match next(&mut t) {
        IbkrInbound::StreamDead { reason } => assert!(reason.contains("reset"), "{reason}"),
        _ => panic!("expected the stream death"),
    }
    assert!(t.next_recv(Duration::from_millis(100)).is_none(), "the pump is done");
}

#[test]
fn a_clean_end_of_the_stream_is_a_stream_death_too() {
    let session = Arc::new(FakeSession::new(Ok(1)));
    let (feed_tx, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let mut t = start(session);
    for _ in 0..3 {
        next(&mut t);
    }
    feed_tx.send(Feed::Close).unwrap();
    assert!(matches!(next(&mut t), IbkrInbound::StreamDead { .. }));
}

/// An idle stream that says when it is DROPPED, as ibapi's `Subscription` drops its hold on the message
/// bus (and so on the socket) when the pump lets go of it.
struct WatchedUpdates {
    dropped: Sender<()>,
}

impl Updates for WatchedUpdates {
    fn poll(&mut self, within: Duration) -> Polled {
        std::thread::sleep(within);
        Polled::Idle
    }
}

impl Drop for WatchedUpdates {
    fn drop(&mut self) {
        let _ = self.dropped.send(());
    }
}

/// **Dropping the transport releases the stream** (and with it ibapi's message bus and the socket). The
/// pump of an IDLE stream never sends, so it never sees its receiver gone: before the stop flag it ran
/// for the life of the process, held the connection open after the session was retired, and the gateway
/// refused every later start with "client id already in use".
#[test]
fn dropping_the_transport_ends_an_idle_pump_and_releases_its_stream() {
    let session = Arc::new(FakeSession::new(Ok(1)));
    let (dropped_tx, dropped_rx) = channel();
    *session.updates.lock().unwrap() = Some(Box::new(WatchedUpdates { dropped: dropped_tx }));
    let t = start(session);
    assert!(
        dropped_rx.recv_timeout(Duration::from_millis(400)).is_err(),
        "a live transport keeps its stream"
    );
    drop(t);
    // One poll (IDLE_POLL, 250 ms) plus slack.
    assert!(
        dropped_rx.recv_timeout(Duration::from_secs(3)).is_ok(),
        "the pump must end and drop the order-update stream after the transport is dropped"
    );
}

// ---- wait_for_end: the one place a quiet wait is told from the end of a subscription ---------------

#[test]
fn a_read_that_answers_at_once_with_nothing_is_the_end() {
    assert!(
        wait_for_end(Duration::from_secs(2), |_| Wait::NoneYet, || true),
        "an ended subscription"
    );
}

#[test]
fn a_read_that_waits_out_its_step_with_nothing_is_not_the_end() {
    let began = Instant::now();
    let ended = wait_for_end(
        Duration::from_millis(300),
        |step| {
            std::thread::sleep(step);
            Wait::NoneYet
        },
        || true,
    );
    assert!(!ended, "it only timed out");
    assert!(began.elapsed() >= Duration::from_millis(300), "and it waited its whole bound");
}

#[test]
fn rows_do_not_end_it_and_a_failure_fails_it() {
    let mut rows = 3;
    let ended = wait_for_end(
        Duration::from_secs(2),
        |_| {
            if rows > 0 {
                rows -= 1;
                Wait::Row
            } else {
                Wait::NoneYet
            }
        },
        || true,
    );
    assert!(ended, "three rows, then the end");
    assert!(!wait_for_end(Duration::from_secs(2), |_| Wait::Failed, || true));
}

fn own() -> OwnOrders {
    OwnOrders { client_id: 7, account: "DU1234567".to_string() }
}

// ---- review 18: R3 (foreign statuses and executions), R4 (the master client), R6 (a disconnect) ------

fn status_of(order_id: i32, client_id: i32) -> OrderUpdate {
    OrderUpdate::OrderStatus(ibapi::orders::OrderStatus {
        order_id,
        client_id,
        status: OrderStatusKind::Cancelled,
        ..ibapi::orders::OrderStatus::default()
    })
}

fn execution_of(order_id: i32, client_id: i32, order_ref: &str) -> OrderUpdate {
    OrderUpdate::ExecutionData(ibapi::orders::ExecutionData {
        execution: ibapi::orders::Execution {
            order_id,
            client_id,
            execution_id: "e1".into(),
            order_ref: order_ref.into(),
            shares: 1.0,
            ..ibapi::orders::Execution::default()
        },
        ..ibapi::orders::ExecutionData::default()
    })
}

/// **R3.** `reqAllOpenOrders` makes TWS send an `orderStatus` for EVERY client's open order. Ids are per API
/// client: another client's order whose id equals one of ours must not become OUR order's `Cancelled`.
#[test]
fn a_status_or_execution_of_another_api_client_is_dropped_before_it_can_meet_our_ids() {
    assert!(translate(status_of(101, 3), &own()).is_none(), "another client's status");
    assert!(translate(execution_of(101, 3, "theirs"), &own()).is_none(), "another client's fill");
    // Ours, and the undecoded/manual 0, pass: 0 is never taken as proof of a stranger.
    let Some(IbkrInbound::OrderStatus(s)) = translate(status_of(101, 7), &own()) else {
        panic!("our own status passes");
    };
    assert_eq!((s.order_id, s.client_id), (101, 7));
    assert!(matches!(translate(status_of(101, 0), &own()), Some(IbkrInbound::OrderStatus(_))));
    let Some(IbkrInbound::ExecutionDetails(e)) =
        translate(execution_of(101, 7, "order-client-id-1"), &own())
    else {
        panic!("our own execution passes");
    };
    assert_eq!((e.client_id, e.order_ref.as_str()), (7, "order-client-id-1"));
}

#[test]
fn the_master_client_is_refused_for_an_execution_account() {
    let refusal = refuse_master_client(0).unwrap_err().to_string();
    assert!(
        refusal.contains("CLIENT_ID credential field") && refusal.contains("1 or more"),
        "the refusal names the key and the fix: {refusal}"
    );
    assert!(refuse_master_client(1).is_ok());
    assert!(refuse_master_client(7).is_ok());
}

/// **R6.** An end seen while the session is DOWN is not an end: ibapi answers a read of a torn-down
/// subscription exactly like one that ended.
#[test]
fn an_end_seen_while_the_session_is_down_is_not_a_completed_snapshot() {
    assert!(wait_for_end(Duration::from_secs(1), |_| Wait::NoneYet, || true));
    assert!(!wait_for_end(Duration::from_secs(1), |_| Wait::NoneYet, || false));
}

/// The handle the real session builds (`IbkrApiSessionClient::snapshot`) is this struct: its `wait` is the
/// production path, over a scripted read and a scripted liveness.
#[test]
fn the_snapshot_handle_reports_completed_only_for_a_connected_end() {
    let connected = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let probe = Arc::clone(&connected);
    let handle: Box<dyn SnapshotHandle> = Box::new(SnapshotRead {
        read: |_| Wait::NoneYet,
        connected: Arc::new(move || probe.load(std::sync::atomic::Ordering::SeqCst)),
    });
    assert!(handle.wait(Duration::from_secs(1)));
    connected.store(false, std::sync::atomic::Ordering::SeqCst);
    let probe = Arc::clone(&connected);
    let handle: Box<dyn SnapshotHandle> = Box::new(SnapshotRead {
        read: |_| Wait::NoneYet,
        connected: Arc::new(move || probe.load(std::sync::atomic::Ordering::SeqCst)),
    });
    assert!(!handle.wait(Duration::from_secs(1)), "a disconnect is not completed");
}

#[test]
fn a_read_is_classified_by_what_it_found() {
    assert!(matches!(classify::<u8, ()>(Some(Ok(1))), Wait::Row));
    assert!(matches!(classify::<u8, ()>(Some(Err(()))), Wait::Failed));
    assert!(matches!(classify::<u8, ()>(None), Wait::NoneYet));
}

// --- a gateway that takes the connection and never answers (the 2026-10-17 incident) -----------------

/// The bound the loopback tests give an open, and the ceiling they hold it to: `ibapi` waits out 30 of its 1 s
/// socket read timeouts for each startup frame (its `STARTUP_STALL`), so an error inside `QUICK` is the bound's doing
/// and not the library's, and a box that ran the test slowly still answers inside it.
pub(crate) const TEST_BOUND: Duration = Duration::from_millis(300);
pub(crate) const QUICK: Duration = Duration::from_secs(10);

/// A loopback listener that never `accept`s and never writes: the kernel completes the TCP connect, the API
/// handshake gets no reply. The listener must outlive the open under test.
pub(crate) fn silent_gateway() -> (std::net::TcpListener, IbkrConfig) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let config = IbkrConfig {
        tier: vike_model::AccountTier::Demo,
        backend: vike_venues::IbkrBackend::Socket,
        host: "127.0.0.1".into(),
        port: listener.local_addr().expect("bound").port(),
        client_id: 1,
        account: "DU0000000".into(),
        cpapi_url: String::new(),
        market_data_type: crate::config::MarketDataType::default(),
        data_client_id: 2,
        reconcile_client_id: 3,
        extended_hours: false,
    };
    (listener, config)
}

#[test]
fn bounded_returns_the_answer_or_a_connect_error_naming_the_step() {
    assert_eq!(bounded("step", Duration::from_secs(5), None, || Ok(7)), Ok(7));
    let began = Instant::now();
    let err = bounded::<()>("slow step", TEST_BOUND, None, || {
        std::thread::sleep(Duration::from_secs(60)); // far past `QUICK`: only a bound that waited it out misses
        Ok(())
    })
    .expect_err("the deadline wins");
    assert!(began.elapsed() < QUICK, "waited {:?}", began.elapsed());
    assert!(
        matches!(&err, IbkrError::Connect(m) if m.starts_with("slow step did not answer within 300 ms")),
        "{err}"
    );
}

/// The exec connect against a gateway that never answers the handshake returns a typed `Connect` error
/// within the bound (the adapter folds it into `AdapterFailed`: the account is NOT RUNNING).
#[test]
fn the_execution_connect_gives_up_on_a_silent_gateway() {
    let (_gateway, config) = silent_gateway();
    let began = Instant::now();
    let got = IbkrTransportSocket::connect_within(&config, TEST_BOUND);
    assert!(matches!(got, Err(IbkrError::Connect(_))), "a silent gateway must not connect");
    assert!(began.elapsed() < QUICK, "waited {:?}", began.elapsed());
}

/// THE WIRING: an exec connect the deadline won (the gateway took the socket and never answered: no link to
/// IBKR) ARMS the gateway's gate, and the NEXT exec connect is refused with the watchdog's words without dialling
/// anything (a refused attempt costs no deadline wait). One connect at a time per gateway, spaced.
#[test]
fn a_timed_out_execution_connect_arms_the_gate_and_the_next_connect_is_refused() {
    let (_gateway, config) = silent_gateway();
    let first = IbkrTransportSocket::connect_within(&config, TEST_BOUND);
    assert!(matches!(first, Err(IbkrError::Connect(_))), "the deadline won");
    // Had it dialled, the silent gateway would answer with the deadline's words ("did not answer within"), not the
    // watchdog's: the text is the observation, no wall-clock margin is asserted.
    let second = IbkrTransportSocket::connect_within(&config, TEST_BOUND);
    let Err(IbkrError::Connect(words)) = second else {
        panic!("armed: the next connect is refused")
    };
    assert!(words.contains("link watchdog") && words.contains("nothing was dialled"), "{words}");
    assert!(!words.contains("did not answer within"), "{words}");
}

/// A refusal of the connection (a closed port: a restart, not a lost link) does NOT arm the gate.
#[test]
fn a_refused_execution_connect_does_not_arm_the_gate() {
    let mut config = silent_gateway().1;
    // A closed port no test's listener can be handed (below every ephemeral range, as a released one
    // is not), and this test's own: the gate (`gateway_gate::gate_for`) is keyed by address.
    config.port = 4;
    assert!(IbkrTransportSocket::connect_within(&config, Duration::from_secs(5)).is_err());
    // A second attempt is dialled again (and refused by the port), not refused by the schedule.
    let Err(IbkrError::Connect(words)) =
        IbkrTransportSocket::connect_within(&config, Duration::from_secs(5))
    else {
        panic!("the port is closed")
    };
    assert!(!words.contains("link watchdog"), "{words}");
}

fn contract_of(canonical: &str) -> IbkrContract {
    crate::instrument::contract::parse_simplified(canonical).expect("a canonical symbol")
}
/// The one order the double saw, placed through the production `place_order`.
fn placed(
    mut t: IbkrTransportSocket,
    session: &FakeSession,
    spec: &IbkrOrderSpec,
    canonical: &str,
) -> Order {
    t.place_order(101, spec, &contract_of(canonical));
    let calls = session.calls.lock().unwrap();
    assert_eq!(calls.submitted.len(), 1, "one order was written");
    calls.submitted[0].1.clone()
}

#[path = "socket_tests/order_flags.rs"]
#[cfg(test)]
mod order_flags;

#[path = "socket_tests/order_id_golden.rs"]
#[cfg(test)]
mod order_id_golden;
