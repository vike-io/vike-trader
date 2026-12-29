//! The shared confirm form's own contract: the verdict table, the dispatch ledger with its lookup
//! window, the admission gate and the closure that ties them. Each venue's lookup is tested in its
//! own crate (`crates/bridges/<venue>/tests/offline/confirm_by_order_client_id.rs`).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use vike_model::events::{CancelCause, OrderCanceled, OrderExpired, OrderRejected, OrderTriggered};
use vike_order_sessions::test_support::{key, name, table};

use super::*;

/// The verdict over a lookup whose found row is live: the accept with its id.
fn resolve(
    order_client_id: &str,
    ts: i64,
    query: Result<Option<String>, VenueApiError>,
    absent_rejects: bool,
) -> Vec<Event> {
    let order_client_id = key(order_client_id);
    resolve_confirm(order_client_id, ts, query, absent_rejects, |id| {
        found_by_state(order_client_id, ts, Some(id.into()), Vec::new())
    })
}

struct Mock<const WINDOW_MS: u64> {
    answer: Result<Option<String>, i64>,
}

impl<const WINDOW_MS: u64> VenueRest for Mock<WINDOW_MS> {
    fn submit_order(&self, _request: &OrderRequest, _: &OrderSessions) -> Vec<Event> {
        Vec::new()
    }
    fn cancel_order_typed(
        &self,
        _: OrderIdKey,
        _: &OrderSessions,
    ) -> Result<crate::rest::OrderCancelAck, crate::refusals::VenueFailure> {
        Ok(crate::rest::OrderCancelAck::Canceled)
    }
}

impl<const WINDOW_MS: u64> ConfirmByOrderClientId for Mock<WINDOW_MS> {
    const LOOKUP_WINDOW: Option<Duration> =
        if WINDOW_MS == 0 { None } else { Some(Duration::from_millis(WINDOW_MS)) };

    fn confirm_when(
        &self,
        key: OrderIdKey,
        _: &OrderSessions,
        ts: i64,
        absent_rejects: bool,
    ) -> Vec<Event> {
        let query = self.answer.clone().map_err(|code| VenueApiError {
            code,
            msg: "stub".into(),
            http_status: None,
        });
        resolve(name(key).as_str(), ts, query, absent_rejects)
    }
}

fn request(order_client_id: &str) -> OrderRequest {
    OrderRequest { order_client_id: key(order_client_id), ..Default::default() }
}

fn failed(code: i64) -> Result<Option<String>, VenueApiError> {
    Err(VenueApiError { code, msg: "x".into(), http_status: None })
}

fn is_accepted_with(events: &[Event], id: &str) -> bool {
    matches!(events, [Event::OrderAccepted(a)] if a.venue_order_id.as_ref().map(|v| v.as_str()) == Some(id))
}

#[test]
fn found_is_the_callers_mapping_whatever_the_dispatch_state() {
    for dispatched in [true, false] {
        let events = resolve("c", 5, Ok(Some("v1".to_string())), dispatched);
        assert!(is_accepted_with(&events, "v1"), "dispatched={dispatched}: {events:?}");
    }
}

/// Decision 0171 item 2 over each thing a venue's mapper can say of a row.
#[test]
fn found_by_state_is_the_accept_then_the_terminal_and_a_refusal_alone() {
    let found = |mapped| found_by_state(key("c"), 5, Some("v".into()), mapped);
    let cancel = || {
        Event::OrderCanceled(OrderCanceled {
            order_client_id: key("c"),
            timestamp: 9,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        })
    };
    let live = Event::OrderAccepted(OrderAccepted {
        order_client_id: key("row"),
        venue_order_id: Some("row-id".into()),
        timestamp: 9,
    });
    assert!(is_accepted_with(&found(Vec::new()), "v"), "the mapper is silent: filled, a new word");
    let replaced = found(vec![live]);
    assert!(is_accepted_with(&replaced, "v"), "the row's own accept is not a second one");
    assert!(
        matches!(&replaced[..], [Event::OrderAccepted(a)] if a.order_client_id == key("c") && a.timestamp == 5)
    );
    assert!(matches!(
        &found(vec![cancel()])[..],
        [Event::OrderAccepted(_), Event::OrderCanceled(c)] if c.timestamp == 9
    ));
    let expired = Event::OrderExpired(OrderExpired { order_client_id: key("c"), timestamp: 9 });
    assert!(matches!(&found(vec![expired])[..], [Event::OrderAccepted(_), Event::OrderExpired(_)]));
    let triggered =
        Event::OrderTriggered(OrderTriggered { order_client_id: key("c"), timestamp: 9 });
    assert!(matches!(
        &found(vec![triggered])[..],
        [Event::OrderAccepted(_), Event::OrderTriggered(_)]
    ));
    let refused = Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id: key("c"),
        timestamp: 9,
        error: None,
    });
    assert!(matches!(&found(vec![refused])[..], [Event::OrderRejected(_)]), "no accept before it");
}

#[test]
fn absent_rejects_only_when_the_dispatch_is_proven() {
    let rejected = resolve("c", 5, Ok(None), true);
    assert!(
        matches!(&rejected[..], [Event::OrderRejected(r)]
            if r.error.map(vike_errors::NestedError::written) == crate::refusals::RefusalBridgeCoreOrder::SubmitAbsent.checked_error()
                && r.error.is_some()),
        "{rejected:?}"
    );
    assert!(resolve("c", 5, Ok(None), false).is_empty(), "not dispatched: silence");
}

/// A failed query says nothing: no id-less accept (the old weak form's answer), no terminal.
#[test]
fn a_failed_query_is_silence_either_way() {
    for absent_rejects in [true, false] {
        for code in [crate::transport::E_TIMEOUT_AMBIGUOUS, -2015, 401, 418, 429, 503] {
            assert!(
                resolve("c", 5, failed(code), absent_rejects).is_empty(),
                "code {code}, absent_rejects {absent_rejects}"
            );
        }
    }
}

/// A submit that blocks until the test lets it return, announcing when it is inside.
struct Blocking {
    entered: Mutex<mpsc::Sender<()>>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl VenueRest for Blocking {
    fn submit_order(&self, _request: &OrderRequest, _: &OrderSessions) -> Vec<Event> {
        lock(&self.entered).send(()).expect("the test is listening");
        lock(&self.release).recv().expect("the test releases the submit");
        Vec::new()
    }
    fn cancel_order_typed(
        &self,
        _: OrderIdKey,
        _: &OrderSessions,
    ) -> Result<crate::rest::OrderCancelAck, crate::refusals::VenueFailure> {
        Ok(crate::rest::OrderCancelAck::Canceled)
    }
}

/// Stamping BEFORE the call (or never) would pass a mock that returns at once; this one is observed
/// while its submit is still in flight: an in-flight POST is not "dispatched", only a returned one is.
#[test]
fn dispatched_marks_an_order_client_id_only_after_its_submit_returned() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let ledger = Arc::new(DispatchLedger::default());
    let rest = VenueRestDispatch {
        rest: Blocking { entered: Mutex::new(entered_tx), release: Mutex::new(release_rx) },
        ledger: ledger.clone(),
    };
    // Keyed on the test thread: the submit's thread has a test table of its own.
    let (a, table) = (request("a"), table());
    std::thread::scope(|s| {
        let submit = s.spawn(|| rest.submit_order(&a, &table));
        entered_rx.recv().expect("the submit started");
        assert!(!ledger.provably_dispatched(key("a"), None), "in flight: not dispatched yet");
        release_tx.send(()).unwrap();
        submit.join().unwrap();
    });
    assert!(ledger.provably_dispatched(key("a"), None), "returned: dispatched");
}

/// The batch door marks every member (a defaulted `submit_batch` would have skipped it).
#[test]
fn dispatched_marks_every_member_of_a_batch() {
    let ledger = Arc::new(DispatchLedger::default());
    let rest = VenueRestDispatch { rest: Mock::<0> { answer: Ok(None) }, ledger: ledger.clone() };
    rest.submit_batch(&[request("b"), request("c")], &table());
    assert!(
        ledger.provably_dispatched(key("b"), None) && ledger.provably_dispatched(key("c"), None)
    );
    assert!(!ledger.provably_dispatched(key("d"), None));
}

#[test]
fn the_ledger_proves_a_dispatch_only_inside_the_window() {
    let ledger = DispatchLedger::default();
    let ago =
        |secs| Instant::now().checked_sub(Duration::from_secs(secs)).expect("a long-lived clock");
    let (old, new) = (key("old"), key("new"));
    ledger.mark_at(old, ago(100));
    ledger.mark(new);
    let window = Some(Duration::from_secs(60));
    assert!(ledger.provably_dispatched(new, window));
    assert!(!ledger.provably_dispatched(old, window), "past the window: absent proves nothing");
    assert!(ledger.provably_dispatched(old, None), "no window stated: any age");
    assert!(!ledger.provably_dispatched(key("never"), None));
}

#[test]
fn the_gate_queues_the_overflow_and_backs_an_order_client_id_off() {
    let gate = ConfirmGate::default();
    let held: Vec<_> = (0..MAX_CONFIRMS_IN_FLIGHT)
        .map(|i| gate.enter(key(&format!("c{i}"))).expect("a free slot"))
        .collect();
    let (admitted_tx, admitted_rx) = mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(|| {
            let permit = gate.enter(key("extra")).expect("queued, not dropped");
            admitted_tx.send(()).unwrap();
            drop(permit);
        });
        assert!(
            admitted_rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "the fifth confirm waits while every slot is taken"
        );
        drop(held);
        admitted_rx.recv_timeout(Duration::from_secs(5)).expect("a freed slot admits the waiter");
    });
    assert_eq!(*lock(&gate.busy), 0, "every permit returned its slot");
    let first = gate.enter(key("again")).expect("slots are free again");
    drop(first);
    assert!(
        gate.enter(key("again")).is_none(),
        "the same order client id inside the backoff is skipped"
    );
    assert!(gate.enter(key("other")).is_some(), "a different order client id is not");
}

/// The closure reads the ledger with THE VENUE'S window: the same absent answer rejects a recent
/// dispatch, and is silence for an undispatched order client id and for one past the window.
#[test]
fn the_closure_rejects_absent_only_for_a_dispatch_inside_the_venues_window() {
    let ledger = Arc::new(DispatchLedger::default());
    let confirm = confirm_closure(Mock::<60_000> { answer: Ok(None) }, ledger.clone(), |_| true);
    let (aged, fresh, table) = (key("aged"), key("fresh"), table());
    assert!(confirm(key("queued"), &table).is_empty(), "still queued: absent proves nothing");
    ledger.mark_at(
        aged,
        Instant::now().checked_sub(Duration::from_secs(120)).expect("a long-lived clock"),
    );
    assert!(confirm(aged, &table).is_empty(), "past the window: the venue may have forgotten it");
    ledger.mark(fresh);
    assert!(matches!(confirm(fresh, &table)[..], [Event::OrderRejected(_)]), "inside the window");
    assert!(
        confirm(fresh, &table).is_empty(),
        "the same order client id inside the backoff is skipped"
    );
}

#[test]
fn a_failed_query_through_the_closure_is_silence_even_after_dispatch() {
    let ledger = Arc::new(DispatchLedger::default());
    ledger.mark(key("c"));
    let confirm = confirm_closure(Mock::<0> { answer: Err(503) }, ledger, |_| true);
    assert!(confirm(key("c"), &table()).is_empty());
}

/// ONE client serves every confirm, and `prepare` (a spot server-time read) runs until it succeeds,
/// then never again.
#[test]
fn the_closure_prepares_its_client_until_it_succeeds_once() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let confirm = confirm_closure(
        Mock::<0> { answer: Ok(Some("v".to_string())) },
        Arc::new(DispatchLedger::default()),
        move |_| seen.fetch_add(1, Ordering::SeqCst) >= 1, // fails the first time, succeeds the second
    );
    for order_client_id in ["a", "b", "c", "d"] {
        assert_eq!(confirm(key(order_client_id), &table()).len(), 1, "{order_client_id}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

/// How long a [`Slow`] lookup waits for company: far past any spawn, so only lookups that never overlap reach it.
const SIDE_BY_SIDE_WITHIN: Duration = Duration::from_secs(10);

/// A venue lookup that holds its slot until the bound's worth of lookups are inside at once, and counts how many run
/// at once. A held slot, not a 150 ms sleep: whether the lookups overlapped is then the gate's answer, never the box's.
struct Slow {
    inside: AtomicUsize,
    most_inside: AtomicUsize,
}

impl VenueRest for Slow {
    fn submit_order(&self, _request: &OrderRequest, _: &OrderSessions) -> Vec<Event> {
        Vec::new()
    }
    fn cancel_order_typed(
        &self,
        _: OrderIdKey,
        _: &OrderSessions,
    ) -> Result<crate::rest::OrderCancelAck, crate::refusals::VenueFailure> {
        Ok(crate::rest::OrderCancelAck::Canceled)
    }
}

impl ConfirmByOrderClientId for Slow {
    const LOOKUP_WINDOW: Option<Duration> = None;

    fn confirm_when(
        &self,
        key: OrderIdKey,
        _: &OrderSessions,
        ts: i64,
        absent_rejects: bool,
    ) -> Vec<Event> {
        let now = self.inside.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_inside.fetch_max(now, Ordering::SeqCst);
        let held_until = Instant::now() + SIDE_BY_SIDE_WITHIN;
        while self.most_inside.load(Ordering::SeqCst) < MAX_CONFIRMS_IN_FLIGHT
            && Instant::now() < held_until
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.inside.fetch_sub(1, Ordering::SeqCst);
        resolve(name(key).as_str(), ts, Ok(Some("v".to_string())), absent_rejects)
    }
}

/// Run `confirm` for each order client id on its own thread (the `ExecutionClientActor` spawns one worker per confirm) and
/// collect every answer.
fn run_concurrently(confirm: &ConfirmFn, order_client_ids: &[OrderIdKey]) -> Vec<Vec<Event>> {
    let table = &table();
    std::thread::scope(|s| {
        let handles: Vec<_> =
            order_client_ids.iter().map(|&c| s.spawn(move || confirm(c, table))).collect();
        handles.into_iter().map(|h| h.join().expect("a confirm worker")).collect()
    })
}

/// The stuck-order ladder asks ONCE per order client id and rejects at its backstop whatever is still unanswered,
/// so a confirm that is dropped is a live order rejected. More confirms than the bound must therefore
/// WAIT for a slot, never be skipped: every one of them answers.
#[test]
fn a_confirm_over_the_bound_waits_for_a_slot_instead_of_being_dropped() {
    let slow = Slow { inside: AtomicUsize::new(0), most_inside: AtomicUsize::new(0) };
    let confirm = confirm_closure(slow, Arc::new(DispatchLedger::default()), |_| true);
    let order_client_ids: Vec<OrderIdKey> =
        (0..MAX_CONFIRMS_IN_FLIGHT + 3).map(|i| key(&format!("w{i}"))).collect();
    let answers = run_concurrently(&confirm, &order_client_ids);
    assert!(answers.iter().all(|a| a.len() == 1), "a queued confirm still answers: {answers:?}");
}

/// Slow confirms (a bybit lookup is up to two 5 s calls) run side by side up to the bound; they are not
/// serialised behind one lock, or the third stuck order's answer lands after the ladder's backstop.
#[test]
fn confirms_run_in_parallel_up_to_the_bound() {
    let slow = Slow { inside: AtomicUsize::new(0), most_inside: AtomicUsize::new(0) };
    let confirm = confirm_closure(slow, Arc::new(DispatchLedger::default()), |_| true);
    let order_client_ids: Vec<OrderIdKey> =
        (0..MAX_CONFIRMS_IN_FLIGHT).map(|i| key(&format!("p{i}"))).collect();
    let started = Instant::now();
    run_concurrently(&confirm, &order_client_ids);
    // Serialised, the first lookup holds its slot the whole `SIDE_BY_SIDE_WITHIN` waiting for company; side by
    // side, the bound's worth of lookups meet and all return at once.
    assert!(started.elapsed() < SIDE_BY_SIDE_WITHIN, "{:?}", started.elapsed());
}
