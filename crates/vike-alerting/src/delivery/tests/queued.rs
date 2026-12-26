//! [`QueuedSink`] tests: the caller's cost is bounded, overflow is counted, shutdown is bounded.

use super::*;
use std::assert_matches;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use vike_log::poll::wait_until;

// ── [`QueuedSink`] — the BOUND on the delivery seam ────────────────────────────────────────
//
// These run in the roster lane like everything else here: no vike crate, no network, no clock
// beyond `Instant`. What they pin is the property the type exists for — the CALLER's cost is
// bounded whatever the endpoint does — plus the two things that make a bound honest: the overflow
// is counted, and the shutdown is bounded too.

/// An endpoint that answers SLOWLY. The real one is bounded only by `UreqTransport`'s 10 s.
struct SleepySink {
    delay: Duration,
    seen: Arc<AtomicU64>,
}

impl AlertSink for SleepySink {
    fn deliver(&self, _alert: &FiredAlert) {
        std::thread::sleep(self.delay);
        self.seen.fetch_add(1, Ordering::Relaxed);
    }
}

/// An endpoint that does not answer at ALL until released — a black-holed webhook, the shape
/// that parked the recorder's tick loop. The hard cap is so a failing test cannot leave a
/// thread wedged for the life of the test binary.
struct WedgedSink {
    entered: Arc<AtomicBool>,
    release: Arc<AtomicBool>,
}

impl AlertSink for WedgedSink {
    fn deliver(&self, _alert: &FiredAlert) {
        self.entered.store(true, Ordering::Relaxed);
        let cap = Instant::now() + Duration::from_secs(30);
        while !self.release.load(Ordering::Relaxed) && Instant::now() < cap {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// **The deliverable.** Six alerts into a sink that does not answer until it is released, and the
/// caller is back in single-digit milliseconds. Unwrapped, this is the loop the recorder's stop flag
/// sat behind.
///
/// The sink is held, not slept (it was 500 ms a delivery, with the ceiling at one delivery): the
/// release comes only after the ceiling, so a caller parked on even ONE delivery is held to the sink's
/// own 30 s cap, and the ceiling can be seconds wide with a loaded CI lane still nowhere near it. The
/// count assertion below is the other half and is not timing-sensitive at all.
#[test]
fn a_slow_sink_never_parks_the_caller() {
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let (sink, stop) = QueuedSink::spawn(
        "slow",
        16,
        Box::new(WedgedSink { entered: entered.clone(), release: release.clone() }),
    );

    let began = Instant::now();
    for _ in 0..6 {
        sink.deliver(&alert(&["slow"], true));
    }
    let dispatched = began.elapsed();
    assert!(
        dispatched < Duration::from_secs(10),
        "six dispatches took {dispatched:?} — the caller waited on the endpoint for at least \
             one whole delivery, which is the whole defect"
    );

    // …and nothing VANISHED: everything is either delivered or counted as abandoned at stop.
    // The budget covers the drain with room for a loaded box: an `Abandoned` here would be the
    // box, not the type.
    release.store(true, Ordering::Relaxed);
    let outcome = stop.shutdown(Duration::from_secs(10));
    assert_matches!(outcome, QueuedSinkOutcome::Joined { .. }, "{outcome:?}");
    assert_eq!(
        outcome.delivered() + outcome.dropped(),
        6,
        "every alert is accounted for, delivered or dropped: {outcome:?}"
    );
}

/// A wedged endpoint fills the queue, and past it alerts are DROPPED — bounded memory, a
/// caller that still returns, and a count an operator can read. The one thing that must never
/// happen is a silent loss, so the count is the assertion.
///
/// The wall-clock ceiling on the ten dispatches is 10 s — >1000x their quiet-box cost — because
/// the regression it guards is a `send` where a `try_send` belongs, and that parks the caller
/// until the wedged sink's own 30 s cap: any ceiling under that catches it, so the ceiling is
/// sized for a loaded lane rather than for precision.
#[test]
fn an_overflowing_queue_drops_and_counts_rather_than_blocking() {
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let (sink, stop) = QueuedSink::spawn(
        "wedged",
        2,
        Box::new(WedgedSink { entered: entered.clone(), release: release.clone() }),
    );

    let began = Instant::now();
    for _ in 0..10 {
        sink.deliver(&alert(&["wedged"], true));
    }
    let dispatched = began.elapsed();
    assert!(
        dispatched < Duration::from_secs(10),
        "the caller blocked ({dispatched:?}) — a full queue must DROP, never wait"
    );
    // At most 2 in the queue plus at most 1 in the worker's hand ⇒ 7 or 8 dropped, depending on
    // whether the worker had taken one yet. Both are correct; a range is the honest assertion.
    let dropped = sink.dropped();
    assert!(
        (7..=8).contains(&dropped),
        "expected the overflow past capacity 2 to be dropped and counted, got {dropped}"
    );

    release.store(true, Ordering::Relaxed);
    let outcome = stop.shutdown(Duration::from_secs(5));
    assert_eq!(
        outcome.delivered() + outcome.dropped(),
        10,
        "delivered + dropped must still account for every alert: {outcome:?}"
    );
}

/// Routing is consulted BEFORE a queue slot is spent, so a target that is not named cannot have
/// its queue filled by alerts meant for another one — the failure this prevents is the ONE
/// alert routed here being the one dropped.
#[test]
fn a_queue_slot_is_never_spent_on_an_alert_this_target_ignores() {
    let fake = FakeTransport::default();
    let hook = WebhookSink::new(telegram_config("t", "c"), fake.clone());
    let (sink, stop) = QueuedSink::spawn("telegram", 1, Box::new(hook));

    for _ in 0..50 {
        sink.deliver(&alert(&["webhook"], false)); // routed to a DIFFERENT target
    }
    sink.deliver(&alert(&["telegram"], false)); // …and the one that is routed here

    assert!(
        wait_until(Duration::from_secs(5), || fake.calls.lock().unwrap().len() == 1),
        "the routed alert never reached the transport"
    );
    assert_eq!(sink.dropped(), 0, "50 unrouted alerts must cost no queue slot at all");
    let outcome = stop.shutdown(Duration::from_secs(5));
    assert_eq!(outcome.delivered(), 1, "{outcome:?}");
}

/// The shutdown is BOUNDED, and it says so when it gives up. A worker caught inside a delivery
/// cannot be interrupted, so the alternative — a plain `join()` — would add the endpoint's
/// whole timeout to its owner's teardown, which on the recorder is sized against a systemd
/// `TimeoutStopSec=`.
#[test]
fn shutdown_abandons_a_worker_stuck_in_a_delivery_within_its_budget() {
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let (sink, stop) = QueuedSink::spawn(
        "stuck",
        4,
        Box::new(WedgedSink { entered: entered.clone(), release: release.clone() }),
    );
    sink.deliver(&alert(&["stuck"], true));
    assert!(
        wait_until(Duration::from_secs(5), || entered.load(Ordering::Relaxed)),
        "the worker never entered the delivery, so this test would prove nothing"
    );

    let began = Instant::now();
    let outcome = stop.shutdown(Duration::from_millis(200));
    let waited = began.elapsed();
    assert_matches!(
        outcome,
        QueuedSinkOutcome::Abandoned { mid_delivery: true, .. },
        "a worker that cannot finish must be reported as abandoned MID-DELIVERY — the page \
             was on the wire — not silently joined and not reported as idle: {outcome:?}"
    );
    // Ten seconds against a 200 ms budget: a plain `join()` waits out the sink's 30 s cap, a busy box does not.
    assert!(
        waited < Duration::from_secs(10),
        "the wait must be bounded by the budget it was given; it took {waited:?}"
    );
    // Let the abandoned thread end rather than leaving it wedged for the test binary's life.
    release.store(true, Ordering::Relaxed);
}

/// A budget shorter than one `STOP_POLL` abandons an IDLE worker too — it cannot have woken to
/// read the flag — and that outcome must say the worker was idle, not that a page was on the
/// wire. This is the shape an owner stopping several targets against ONE shared deadline
/// produces for every target after the one that ate the deadline, so a wrong answer here is a
/// false "may not have arrived" in a teardown log, which is the disclosure this type exists for.
#[test]
fn an_idle_worker_abandoned_under_a_zero_budget_is_reported_idle_not_mid_delivery() {
    let seen = Arc::new(AtomicU64::new(0));
    let (sink, stop) = QueuedSink::spawn(
        "idle",
        4,
        Box::new(SleepySink { delay: Duration::ZERO, seen: seen.clone() }),
    );
    // Queue empty, worker parked in its poll: the normal state at a stop. The sink stays ALIVE
    // — dropping it would disconnect the channel and wake the worker into an immediate exit,
    // which is the other path, not this one.
    let outcome = stop.shutdown(Duration::ZERO);
    drop(sink);
    match outcome {
        QueuedSinkOutcome::Abandoned { mid_delivery, delivered, dropped, .. } => {
            assert!(!mid_delivery, "an idle worker was reported as inside a delivery");
            assert_eq!((delivered, dropped), (0, 0));
        }
        // A zero budget can only join a worker that had ALREADY exited, which an idle one has
        // not — but a scheduler that ran it first is not a defect, so this arm is tolerated.
        QueuedSinkOutcome::Joined { delivered, dropped, .. } => {
            assert_eq!((delivered, dropped), (0, 0));
        }
    }
}

/// The envelope guarantee: an alert that lands in the queue AFTER the worker has been told to
/// stop — the slot a drain-then-drop would free and then destroy uncounted — is still either
/// delivered or counted as dropped. `delivered + dropped` reaches the number sent, with no
/// budget for the worker and a producer still running the whole time.
#[test]
fn an_alert_landing_across_the_stop_is_delivered_or_counted_never_lost() {
    let seen = Arc::new(AtomicU64::new(0));
    let (sink, stop) = QueuedSink::spawn(
        "late",
        2,
        Box::new(SleepySink { delay: Duration::from_millis(1), seen: seen.clone() }),
    );
    // Raise the stop with NO budget, so the worker is left to notice on its own — that is the
    // window in which a producer can still land alerts in the buffer.
    let _ = stop.shutdown(Duration::ZERO);
    const SENT: u64 = 40;
    for _ in 0..SENT {
        sink.deliver(&alert(&["late"], true));
        std::thread::sleep(Duration::from_millis(3));
    }
    assert!(
        wait_until(Duration::from_secs(5), || seen.load(Ordering::Relaxed) + sink.dropped()
            == SENT),
        "delivered ({}) + dropped ({}) never reached {SENT}: an alert vanished uncounted",
        seen.load(Ordering::Relaxed),
        sink.dropped()
    );
}

/// Capacity 0 would be a RENDEZVOUS channel, where `try_send` succeeds only when the worker is
/// already parked in `recv` — a "queue" that drops almost everything. It is clamped to 1.
#[test]
fn a_zero_capacity_queue_is_clamped_rather_than_becoming_a_rendezvous() {
    let seen = Arc::new(AtomicU64::new(0));
    let (sink, stop) = QueuedSink::spawn(
        "clamped",
        0,
        Box::new(SleepySink { delay: Duration::from_millis(50), seen: seen.clone() }),
    );
    sink.deliver(&alert(&["clamped"], true));
    assert!(
        wait_until(Duration::from_secs(5), || seen.load(Ordering::Relaxed) == 1),
        "a capacity-0 queue swallowed the alert instead of holding one"
    );
    let outcome = stop.shutdown(Duration::from_secs(5));
    assert_eq!(outcome.delivered(), 1, "{outcome:?}");
}

/// `queued_ureq_webhook_sinks` pairs its two `Vec`s positionally, and spawns nothing for an
/// empty config list — the unconfigured recorder mounts no delivery thread at all.
#[test]
fn the_queued_constructor_pairs_its_outputs_and_spawns_nothing_when_unconfigured() {
    let failed = Arc::new(AtomicU64::new(0));
    let (sinks, stops) =
        queued_ureq_webhook_sinks(Vec::new(), DEFAULT_QUEUE_CAPACITY, &failed, None);
    assert!(sinks.is_empty() && stops.is_empty(), "no targets ⇒ no sinks and no threads");

    let mut full = HashMap::new();
    full.insert("VIKE_ALERT_TELEGRAM_TOKEN".to_string(), "123:ABC".to_string());
    full.insert("VIKE_ALERT_TELEGRAM_CHAT_ID".to_string(), "9001".to_string());
    full.insert("VIKE_ALERT_WEBHOOK_URL".to_string(), "https://example.test/h".to_string());
    let configs = webhook_configs_from_env(&full);
    let (sinks, stops) = queued_ureq_webhook_sinks(configs, DEFAULT_QUEUE_CAPACITY, &failed, None);
    assert_eq!(sinks.len(), 2);
    assert_eq!(stops.iter().map(|s| s.name()).collect::<Vec<_>>(), ["telegram", "webhook"]);
    // Nothing was delivered, so nothing touches the network — the threads are idle and join at
    // once.
    for stop in stops {
        let outcome = stop.shutdown(Duration::from_secs(5));
        assert_matches!(outcome, QueuedSinkOutcome::Joined { .. }, "{outcome:?}");
        assert_eq!(outcome.delivered() + outcome.dropped(), 0);
    }
}
