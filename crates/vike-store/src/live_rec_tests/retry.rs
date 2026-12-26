//! The flush retry policy (`append_with_retry`), exercised without a store.

use super::*;
use vike_data::store::hist::HistoryStoreError;

/// The two failure shapes, by how long a try took: a fast one fails at once, a slow one (the held-lock
/// shape) takes longer than [`SLOW`]. Small, so a whole window of tries costs milliseconds.
const SLOW: Duration = Duration::from_millis(10);
const SLOW_TRY: Duration = Duration::from_millis(30);

/// A try that fails slowly, as a held series lock's spin does.
fn held_lock() -> Result<usize, HistoryStoreError> {
    thread::sleep(SLOW_TRY);
    Err(HistoryStoreError::Io("timeout acquiring series lock".into()))
}

// ---- the flush retry policy (pure — no store needed, so the failure modes are exact) --------

#[test]
fn append_retry_does_not_re_run_a_success() {
    let mut calls = 0u32;
    // A long retry delay proves the success path never sleeps: a test that reached the sleep
    // would hang for 30s rather than finish instantly.
    let (res, attempts) = append_with_retry(
        || {
            calls += 1;
            Ok(3)
        },
        Duration::from_secs(30),
        Duration::from_secs(1),
        Duration::from_secs(30),
        &AtomicBool::new(false),
    );
    assert_eq!(res.expect("ok"), 3);
    assert_eq!(attempts, 1);
    assert_eq!(calls, 1, "a successful append must not be repeated");
}

#[test]
fn append_retry_recovers_a_transient_fast_failure() {
    let mut calls = 0u32;
    let (res, attempts) = append_with_retry(
        || {
            calls += 1;
            if calls == 1 { Err(HistoryStoreError::Io("transient".into())) } else { Ok(7) }
        },
        Duration::ZERO,
        Duration::from_secs(1),
        Duration::from_secs(30),
        &AtomicBool::new(false),
    );
    assert_eq!(res.expect("recovered"), 7, "the retry's rows are NOT lost");
    assert_eq!(attempts, 2);
    assert_eq!(calls, 2, "one failure, one retry, done");
}

#[test]
fn append_retry_gives_up_after_exactly_one_extra_attempt() {
    let mut calls = 0u32;
    let (res, attempts) = append_with_retry(
        || {
            calls += 1;
            Err(HistoryStoreError::Io("boom".into()))
        },
        Duration::ZERO,
        Duration::from_secs(1),
        Duration::from_secs(30),
        &AtomicBool::new(false),
    );
    assert!(res.is_err(), "a permanent failure still fails");
    assert_eq!(attempts, 2, "bounded: ONE retry of a fast failure, never an unbounded loop");
    assert_eq!(calls, 2, "the append ran exactly twice, then the caller discards");
}

/// **A held series lock keeps its batch: the slow failure is tried again until the lock frees** (the
/// lock-timeout DISCARD this replaced lost two the CI box book batches of 5,000 rows to a compaction).
#[test]
fn a_slow_failure_is_tried_again_until_the_lock_frees() {
    let mut calls = 0u32;
    let (res, attempts) = append_with_retry(
        || {
            calls += 1;
            if calls <= 3 { held_lock() } else { Ok(5) }
        },
        Duration::ZERO,
        SLOW,
        Duration::from_secs(30),
        &AtomicBool::new(false),
    );
    assert_eq!(res.expect("written once the lock freed"), 5);
    assert_eq!(attempts, 4, "three tries on the held lock, the fourth after it freed");
}

/// **The bound**: past `lock_window` from the first try, a lock still held is given up and the batch is
/// left to the caller to count as `discarded` and warn (`flush_buffer_with`), so a wedged lock cannot hold
/// a writer, or its batch, for ever.
#[test]
fn past_the_window_a_held_lock_is_given_up() {
    let window = Duration::from_millis(100);
    let started = Instant::now();
    let (res, attempts) =
        append_with_retry(held_lock, Duration::ZERO, SLOW, window, &AtomicBool::new(false));
    let took = started.elapsed();
    assert!(res.is_err(), "a lock held past the window still fails");
    assert!(attempts >= 2, "tried again inside the window: {attempts} attempt(s)");
    assert!(took >= window, "given up only once the window passed: {took:?}");
    assert!(
        took < window + SLOW_TRY * 20,
        "given up at the first failed try past the window, not later: {took:?} over {attempts} tries"
    );
}

/// **At a stop a held lock gets the one try**: the stop's flag ends the wait, so the final flush fits the
/// daemon's stop budget (`crates/vike-datahub/src/recorder.rs`'s `SHUTDOWN_DEADLINE_SECS`).
#[test]
fn at_a_stop_a_held_lock_is_not_tried_again() {
    let mut calls = 0u32;
    let (res, attempts) = append_with_retry(
        || {
            calls += 1;
            held_lock()
        },
        Duration::ZERO,
        SLOW,
        Duration::from_secs(30),
        &AtomicBool::new(true),
    );
    assert!(res.is_err());
    assert_eq!(attempts, 1, "a slow failure at a stop is not retried");
    assert_eq!(calls, 1);
}
