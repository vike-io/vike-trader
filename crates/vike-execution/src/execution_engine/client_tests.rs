use super::*;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

type Sent = Result<(), &'static str>;

/// A client of the shape the simplest venue bridge has: it sends and cancels and overrides nothing else.
/// What the trait's defaults do to it IS the additive-growth claim.
#[derive(Default)]
struct PlainClient {
    cancels: Vec<(OrderIdKey, OrderCancelIntent)>,
}

impl ExecutionClient for PlainClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        Ok(())
    }
    fn cancel(
        &mut self,
        key: OrderIdKey,
        _sessions: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Sent {
        self.cancels.push((key, intent));
        Ok(())
    }
}

/// A client that meters its cancels (the Polymarket shape), recording through a shared handle so it stays
/// observable after it has been BOXED.
#[derive(Default)]
struct IntentClient {
    seen: std::sync::Arc<std::sync::Mutex<Vec<(OrderIdKey, OrderCancelIntent)>>>,
}

impl ExecutionClient for IntentClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        Ok(())
    }
    fn cancel(
        &mut self,
        key: OrderIdKey,
        _sessions: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Sent {
        self.seen.lock().expect("seen").push((key, intent));
        Ok(())
    }
    fn cancel_batch(
        &mut self,
        keys: &[OrderIdKey],
        _sessions: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Sent {
        // a native batch: one entry per key, the batch's intent on each
        self.seen.lock().expect("seen").extend(keys.iter().map(|&k| (k, intent)));
        Ok(())
    }
}

/// A client that wires the phase-one seam, recording through a shared handle so it stays
/// observable after it has been BOXED.
#[derive(Default)]
struct DetachClient {
    seen: std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>,
}

impl ExecutionClient for DetachClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        Ok(())
    }
    fn cancel(&mut self, _: OrderIdKey, _: &Arc<OrderSessions>, _: OrderCancelIntent) -> Sent {
        Ok(())
    }
    fn begin_detach(&mut self) {
        self.seen.lock().expect("seen").push("begin");
    }
    fn detach(&mut self) {
        self.seen.lock().expect("seen").push("detach");
    }
}

/// The backward-compatibility claim for the teardown seam, stated as a test: a venue that never
/// heard of `begin_detach` inherits a no-op, so phase one is free where it buys nothing and no
/// bridge is forced to change. `PlainClient` overrides neither method, and calling both must
/// leave it exactly as it was.
#[test]
fn a_venue_that_wired_no_begin_detach_is_untouched_by_phase_one() {
    let mut c = PlainClient::default();
    c.begin_detach();
    c.detach();
    assert!(c.cancels.is_empty(), "phase one must not place venue traffic of any kind");
}

/// The trait-object impl must DELEGATE `begin_detach`: a boxed client falling through to the
/// default would be silently skipped by the core's raise-all phase — the shadowing hazard the
/// `Box<dyn …>` impl's doc exists for, invisible without an assertion.
#[test]
fn a_boxed_client_keeps_its_begin_detach_override() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut boxed: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(DetachClient { seen: std::sync::Arc::clone(&seen) });
    boxed.begin_detach();
    boxed.detach();
    assert_eq!(
        *seen.lock().expect("seen"),
        vec!["begin", "detach"],
        "the boxed impl must delegate BOTH halves, in order"
    );
}

/// The ONE cancel door carries its intent: a venue that implements only `cancel` receives every cancel through
/// it, a batch's and a numbered one's too, each with the intent it was issued under, unchanged and undropped.
#[test]
fn a_venue_that_implements_only_cancel_receives_every_cancel_with_its_intent() {
    let sessions = Arc::new(OrderSessions::new());
    let mut c = PlainClient::default();
    c.cancel(key("plain"), &sessions, OrderCancelIntent::Unspecified).unwrap();
    c.cancel(key("routine"), &sessions, OrderCancelIntent::Routine).unwrap();
    c.cancel_batch(&[key("b1"), key("b2")], &sessions, OrderCancelIntent::RiskOff).unwrap();
    // a venue cannot be told the cause a cancel is sent for: the numbered doors' defaults drop it
    let (routine, risk_off) = (OrderCancelIntent::Routine, OrderCancelIntent::RiskOff);
    c.cancel_numbered(key("n1"), &sessions, None, routine, CancelCause::Oco).unwrap();
    c.cancel_batch_numbered(&[key("n2")], &sessions, &[None], risk_off, CancelCause::Rebalance)
        .unwrap();
    assert_eq!(
        c.cancels,
        vec![
            (key("plain"), OrderCancelIntent::Unspecified),
            (key("routine"), OrderCancelIntent::Routine),
            (key("b1"), OrderCancelIntent::RiskOff),
            (key("b2"), OrderCancelIntent::RiskOff),
            (key("n1"), OrderCancelIntent::Routine),
            (key("n2"), OrderCancelIntent::RiskOff),
        ]
    );
}

/// The trait-object impl must DELEGATE the cancel doors: a boxed client with a native batch that fell through to
/// the default would be un-batched, and one whose cancel the box shadowed would lose the intent — exactly the
/// shadowing hazard the `Box<dyn …>` impl's own doc was written for.
#[test]
fn a_boxed_client_keeps_its_cancel_overrides() {
    let sessions = Arc::new(OrderSessions::new());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut boxed: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(IntentClient { seen: std::sync::Arc::clone(&seen) });
    boxed.cancel(key("c1"), &sessions, OrderCancelIntent::Routine).unwrap();
    boxed.cancel_batch(&[key("c2")], &sessions, OrderCancelIntent::RiskOff).unwrap();
    boxed.cancel(key("c3"), &sessions, OrderCancelIntent::Unspecified).unwrap();
    assert_eq!(
        *seen.lock().expect("seen"),
        vec![
            (key("c1"), OrderCancelIntent::Routine),
            (key("c2"), OrderCancelIntent::RiskOff),
            (key("c3"), OrderCancelIntent::Unspecified),
        ],
        "the boxed impl must delegate both cancel doors with their intent"
    );
}

/// What a numbered cancel door was handed: the order's key, the core's number of it, the cause.
type CausedCancel = (OrderIdKey, Option<crate::OrderCoreId>, CancelCause);

/// A client that answers its cancels itself (the paper book's shape, the gateway lease's): it takes the NUMBERED
/// doors, recording through a shared handle so it stays observable after it has been BOXED.
#[derive(Default)]
struct CauseClient {
    seen: std::sync::Arc<std::sync::Mutex<Vec<CausedCancel>>>,
}

impl ExecutionClient for CauseClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        Ok(())
    }
    fn cancel(&mut self, _: OrderIdKey, _: &Arc<OrderSessions>, _: OrderCancelIntent) -> Sent {
        Err("the plain door: the cause was dropped on the way")
    }
    fn cancel_numbered(
        &mut self,
        key: OrderIdKey,
        _sessions: &Arc<OrderSessions>,
        order: Option<crate::OrderCoreId>,
        _intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Sent {
        self.seen.lock().expect("seen").push((key, order, cause));
        Ok(())
    }
    fn cancel_batch_numbered(
        &mut self,
        keys: &[OrderIdKey],
        _sessions: &Arc<OrderSessions>,
        orders: &[Option<crate::OrderCoreId>],
        _intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Sent {
        let caused = keys.iter().zip(orders).map(|(&key, &order)| (key, order, cause));
        self.seen.lock().expect("seen").extend(caused);
        Ok(())
    }
}

/// The trait-object impl must DELEGATE the numbered cancel doors with the cause the cancel is sent for: a boxed
/// client that fell through to their defaults would be handed every cancel by its plain door, the cause and the
/// number dropped, and would answer `user` for a cancel the core sent for an OCO (the Box impl's shadowing hazard).
#[test]
fn a_boxed_client_is_handed_the_cause_and_the_number_of_a_cancel() {
    let sessions = Arc::new(OrderSessions::new());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut boxed: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(CauseClient { seen: std::sync::Arc::clone(&seen) });
    let number = crate::OrderCoreId::new(0, 1);
    let (unspecified, routine) = (OrderCancelIntent::Unspecified, OrderCancelIntent::Routine);
    assert_eq!(
        boxed.cancel_numbered(key("c1"), &sessions, Some(number), unspecified, CancelCause::Oco),
        Ok(())
    );
    let (keys, numbers) = ([key("c2"), key("c3")], [None, Some(number)]);
    assert_eq!(
        boxed.cancel_batch_numbered(&keys, &sessions, &numbers, routine, CancelCause::Rebalance),
        Ok(())
    );
    assert_eq!(
        *seen.lock().expect("seen"),
        vec![
            (key("c1"), Some(number), CancelCause::Oco),
            (key("c2"), None, CancelCause::Rebalance),
            (key("c3"), Some(number), CancelCause::Rebalance),
        ],
        "the boxed impl must delegate both numbered cancel doors with their cause"
    );
}

/// A client that refuses every submit (the shape of a client whose check failed): a batch stops at the refusal
/// and answers it, and a numbered or born submit passes it through, so the caller rejects instead of losing it.
struct RefusingClient(usize);

impl ExecutionClient for RefusingClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        self.0 += 1;
        Err(ORDER_KEY_NOT_IN_TABLE)
    }
    fn cancel(&mut self, _: OrderIdKey, _: &Arc<OrderSessions>, _: OrderCancelIntent) -> Sent {
        Err(ORDER_KEY_NOT_IN_TABLE)
    }
}

#[test]
fn a_refusal_passes_through_every_default_door() {
    let sessions = Arc::new(OrderSessions::new());
    let order = OrderRequest { order_client_id: key("c1"), ..Default::default() };
    let mut c = RefusingClient(0);
    let symbol = vike_marketdata::Symbol::new("BTCUSDT");
    assert_eq!(
        c.submit_batch(&[order.clone(), order.clone()], &sessions),
        Err(ORDER_KEY_NOT_IN_TABLE)
    );
    assert_eq!(c.0, 1, "the batch stops at the first refusal");
    assert_eq!(c.submit_numbered(&order, &sessions, None, symbol), Err(ORDER_KEY_NOT_IN_TABLE));
    let born = c.submit_born(&order, &sessions, crate::OrderCoreId::new(0, 1), symbol);
    assert_eq!(born, Err(ORDER_KEY_NOT_IN_TABLE));
    let mut held = order.clone();
    let held = vike_model::OrderRequestPlain::write(&mut held, None).expect("a plain market");
    let plain = c.submit_born_plain(held.lent(), &sessions, crate::OrderCoreId::new(0, 1), symbol);
    assert_eq!(plain, Err(ORDER_KEY_NOT_IN_TABLE));
    let id = crate::OrderCoreId::new(0, 1);
    let closing = c.submit_born_plain_reduce_only(held.lent(), &sessions, id, symbol);
    assert_eq!(closing, Err(ORDER_KEY_NOT_IN_TABLE));
    let risk_off = OrderCancelIntent::RiskOff;
    assert_eq!(
        c.cancel_batch_numbered(&[key("c1")], &sessions, &[None], risk_off, CancelCause::User),
        Err(ORDER_KEY_NOT_IN_TABLE)
    );
}

/// The doors a book was sent by, shared so they stay observable once the book is boxed.
type Doors = std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>;
type Born = Result<Option<vike_model::LifecycleStep>, &'static str>;

/// A book that answers by return and has no plain door of its own: the trait's default is its plain door.
struct BornClient(Doors);

impl ExecutionClient for BornClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        Ok(())
    }
    fn cancel(&mut self, _: OrderIdKey, _: &Arc<OrderSessions>, _: OrderCancelIntent) -> Sent {
        Ok(())
    }
    fn submit_born(
        &mut self,
        _: &OrderRequest,
        _: &Arc<OrderSessions>,
        _: crate::OrderCoreId,
        _: vike_marketdata::Symbol,
    ) -> Born {
        self.0.lock().expect("doors").push("born");
        Ok(None)
    }
}

/// A book with a plain door of its own (the paper book's shape).
struct PlainDoorClient(Doors);

impl ExecutionClient for PlainDoorClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        Ok(())
    }
    fn cancel(&mut self, _: OrderIdKey, _: &Arc<OrderSessions>, _: OrderCancelIntent) -> Sent {
        Ok(())
    }
    fn submit_born(
        &mut self,
        _: &OrderRequest,
        _: &Arc<OrderSessions>,
        _: crate::OrderCoreId,
        _: vike_marketdata::Symbol,
    ) -> Born {
        self.0.lock().expect("doors").push("born");
        Ok(None)
    }
    fn submit_born_plain(
        &mut self,
        _: vike_model::OrderRequestPlain<&OrderRequest>,
        _: &Arc<OrderSessions>,
        _: crate::OrderCoreId,
        _: vike_marketdata::Symbol,
    ) -> Born {
        self.0.lock().expect("doors").push("plain");
        Ok(None)
    }
    fn submit_born_plain_reduce_only(
        &mut self,
        _: vike_model::OrderRequestPlain<&OrderRequest>,
        _: &Arc<OrderSessions>,
        _: crate::OrderCoreId,
        _: vike_marketdata::Symbol,
    ) -> Born {
        self.0.lock().expect("doors").push("plain-reduce-only");
        Ok(None)
    }
}

/// A client with no plain door takes a plain order by its `submit_born` (the trait's default), a reduce-only one too,
/// and a BOXED book keeps its own plain doors: the boxed impl forwards both, where the default would send the order by
/// the full door.
#[test]
fn the_plain_door_defaults_to_submit_born_and_is_forwarded_when_boxed() {
    let sessions = Arc::new(OrderSessions::new());
    let order = OrderRequest { order_client_id: key("c1"), ..Default::default() };
    let (symbol, id) = (vike_marketdata::Symbol::new("BTCUSDT"), crate::OrderCoreId::new(0, 1));
    let doors = Doors::default();
    let mut without: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(BornClient(doors.clone()));
    let mut with: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(PlainDoorClient(doors.clone()));
    let mut held = order.clone();
    let held = vike_model::OrderRequestPlain::write(&mut held, None).expect("a plain market");
    let mut closing = OrderRequest { reduce_only: true, ..order.clone() };
    let closing =
        vike_model::OrderRequestPlain::write(&mut closing, None).expect("a plain market close");
    assert_eq!(without.submit_born_plain(held.lent(), &sessions, id, symbol), Ok(None));
    assert_eq!(
        without.submit_born_plain_reduce_only(closing.lent(), &sessions, id, symbol),
        Ok(None)
    );
    assert_eq!(with.submit_born_plain(held.lent(), &sessions, id, symbol), Ok(None));
    assert_eq!(with.submit_born_plain_reduce_only(closing.lent(), &sessions, id, symbol), Ok(None));
    assert_eq!(with.submit_born(&order, &sessions, id, symbol), Ok(None));
    assert_eq!(
        *doors.lock().expect("doors"),
        ["born", "born", "plain", "plain-reduce-only", "born"]
    );
}

/// A client that moves triggers, recording through a shared handle so it stays observable boxed.
#[derive(Default)]
struct TriggerClient {
    seen: std::sync::Arc<std::sync::Mutex<Vec<(OrderIdKey, f64)>>>,
}

impl ExecutionClient for TriggerClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        Ok(())
    }
    fn cancel(&mut self, _: OrderIdKey, _: &Arc<OrderSessions>, _: OrderCancelIntent) -> Sent {
        Ok(())
    }
    fn modify_trigger(
        &mut self,
        order: &OrderRequest,
        _sessions: &Arc<OrderSessions>,
        _new_quantity: Option<f64>,
        _new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Sent {
        self.seen.lock().expect("seen").push((order.order_client_id, new_trigger_price));
        Ok(())
    }
}

/// A client that never heard of a trigger modify REFUSES one in words (the caller publishes them)
/// and sends nothing, and a boxed client that moves triggers keeps its override.
#[test]
fn a_trigger_modify_is_refused_by_default_and_forwarded_when_boxed() {
    let sessions = Arc::new(OrderSessions::new());
    let order = OrderRequest { order_client_id: key("c1"), ..Default::default() };
    let mut plain = PlainClient::default();
    assert_eq!(
        plain.modify_trigger(&order, &sessions, None, Some(94.0), 95.0),
        Err(super::super::TRIGGER_MODIFY_UNSUPPORTED_REASON)
    );
    assert_eq!(plain.modify(&order, &sessions, None, Some(94.0)), Ok(()), "a modify no-ops");
    assert!(plain.cancels.is_empty(), "the refusal places no venue traffic");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut boxed: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(TriggerClient { seen: std::sync::Arc::clone(&seen) });
    assert_eq!(boxed.modify_trigger(&order, &sessions, None, None, 96.0), Ok(()));
    assert_eq!(*seen.lock().expect("seen"), vec![(key("c1"), 96.0)]);
}

/// A client that keeps its books by position and records the position each bar came with, through a shared
/// handle so it stays observable after it has been BOXED.
#[derive(Default)]
struct BookClient {
    at: std::sync::Arc<std::sync::Mutex<Vec<usize>>>,
}

impl ExecutionClient for BookClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        Ok(())
    }
    fn cancel(&mut self, _: OrderIdKey, _: &Arc<OrderSessions>, _: OrderCancelIntent) -> Sent {
        Ok(())
    }
    fn book_index(&self, _symbol: vike_marketdata::Symbol) -> Option<usize> {
        Some(7)
    }
    fn on_bar_sides_at(
        &mut self,
        book: usize,
        _bar: &vike_marketdata::Bar,
        _sides: Option<&vike_marketdata::BarSides>,
    ) {
        self.at.lock().expect("at").push(book);
    }
}

/// A client that keeps no books by position answers none, and a boxed one that does keeps both overrides (a
/// default that fell through would plan no position and drop the one handed in).
#[test]
fn a_book_position_is_none_by_default_and_forwarded_when_boxed() {
    let symbol = vike_marketdata::Symbol::new("BTCUSDT");
    assert_eq!(PlainClient::default().book_index(symbol), None);
    let at = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut boxed: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(BookClient { at: std::sync::Arc::clone(&at) });
    assert_eq!(boxed.book_index(symbol), Some(7));
    boxed.on_bar_sides_at(7, &vike_marketdata::Bar::ohlcv(0, 1.0, 1.0, 1.0, 1.0, 0.0), None);
    assert_eq!(*at.lock().expect("at"), vec![7]);
}

/// A client that translates its wire id and records what the restore announced, through a
/// shared handle so it stays observable after it has been BOXED.
#[derive(Default)]
struct WireClient {
    adopted: std::sync::Arc<std::sync::Mutex<Vec<RestoredOrder>>>,
}

impl ExecutionClient for WireClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        Ok(())
    }
    fn cancel(&mut self, _: OrderIdKey, _: &Arc<OrderSessions>, _: OrderCancelIntent) -> Sent {
        Ok(())
    }
    fn wire_id_for(&self, key: OrderIdKey, sessions: &Arc<OrderSessions>) -> Option<OrderIdKey> {
        render_order_key(sessions, key).ok().map(|text| sessions.parse(&format!("0x{text}")))
    }
    fn adopt_restored(&mut self, orders: &[RestoredOrder], _sessions: &Arc<OrderSessions>) {
        self.adopted.lock().expect("adopted").extend(orders.iter().cloned());
    }
}

/// The backward-compatibility claim for the restore seam, stated as a test: a venue that never
/// heard of `wire_id_for` / `adopt_restored` echoes its order client id (`None`) and learns nothing (a
/// no-op).
#[test]
fn a_venue_that_wired_no_restore_seam_echoes_its_order_client_id_and_learns_nothing() {
    let sessions = Arc::new(OrderSessions::new());
    let c1 = sessions.parse("c1");
    let mut c = PlainClient::default();
    assert_eq!(
        c.wire_id_for(c1, &sessions),
        None,
        "the default is: the report names the order client id itself"
    );
    c.adopt_restored(&[RestoredOrder::new(c1, "BTCUSDT")], &sessions);
    assert!(c.cancels.is_empty(), "announcing a restored order must place no venue traffic");
}

/// The trait-object impl must DELEGATE both restore methods: a boxed Hyperliquid-shaped client
/// that fell through to the defaults would silently restore nothing (the pass would find no wire
/// id and the client would never learn the order) — the shadowing hazard the `Box<dyn …>`
/// impl's doc exists for.
#[test]
fn a_boxed_client_keeps_its_restore_seam_overrides() {
    let sessions = Arc::new(OrderSessions::new());
    let c1 = sessions.parse("c1");
    let adopted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut boxed: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(WireClient { adopted: std::sync::Arc::clone(&adopted) });
    assert_eq!(boxed.wire_id_for(c1, &sessions), Some(sessions.parse("0xc1")));
    let taught =
        RestoredOrder { venue_order_id: Some("v1".into()), ..RestoredOrder::new(c1, "BTC") };
    boxed.adopt_restored(std::slice::from_ref(&taught), &sessions);
    assert_eq!(
        *adopted.lock().expect("adopted"),
        vec![taught],
        "the boxed impl must delegate adopt_restored, venue order id and all"
    );
}

/// A key of ANOTHER table is refused (plan D's N5″-5): it renders empty in this one, so [`render_order_key`], the
/// one check before a client sends an order's text, answers [`ORDER_KEY_NOT_IN_TABLE`] and nothing leaves with an
/// empty id; a key of this table renders to its text.
#[test]
fn a_key_of_another_table_is_refused() {
    let sessions = Arc::new(OrderSessions::new());
    let c1 = sessions.parse("c1");
    let stranger = OrderSessions::new().parse("elsewhere");
    let empty = Arc::new(OrderSessions::new());
    assert_eq!(render_order_key(&sessions, c1), Ok(OrderClientId::new("c1")));
    assert_eq!(render_order_key(&empty, stranger), Err(ORDER_KEY_NOT_IN_TABLE));
    let boxed: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(WireClient::default());
    assert_eq!(boxed.wire_id_for(stranger, &empty), None, "a stranger has no wire id");
}

/// A paper-book-shaped client that wants the in-bar facts and keeps what it is told.
#[derive(Default)]
struct FactsClient {
    told: std::sync::Arc<std::sync::Mutex<Vec<(OrderIdKey, vike_model::InBarOrderFacts)>>>,
}

impl ExecutionClient for FactsClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        Ok(())
    }
    fn cancel(&mut self, _: OrderIdKey, _: &Arc<OrderSessions>, _: OrderCancelIntent) -> Sent {
        Ok(())
    }
    fn wants_in_bar_facts(&self) -> bool {
        true
    }
    fn in_bar_facts(
        &mut self,
        _symbol: vike_marketdata::Symbol,
        order: OrderIdKey,
        facts: vike_model::InBarOrderFacts,
    ) {
        self.told.lock().expect("told").push((order, facts));
    }
}

/// The trait-object impl must DELEGATE both facts doors: a boxed paper book falling through to the defaults would
/// say it wants nothing and hear nothing, so every in-bar rule that reads a fact would go quiet. A plain client
/// wants none.
#[test]
fn a_boxed_client_forwards_both_facts_doors() {
    let facts = vike_model::InBarOrderFacts { exit: None, delivered_at: Some(100.0) };
    let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut boxed: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(FactsClient { told: std::sync::Arc::clone(&told) });
    assert!(boxed.wants_in_bar_facts(), "the boxed impl must delegate wants_in_bar_facts");
    boxed.in_bar_facts("BTCUSDT".into(), key("a"), facts);
    assert_eq!(*told.lock().expect("told"), vec![(key("a"), facts)], "and in_bar_facts");
    let plain: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(PlainClient::default());
    assert!(!plain.wants_in_bar_facts(), "a client that never heard of the seam wants nothing");
}
