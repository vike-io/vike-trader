//! The retry policy over a scripted wire: nothing sleeps or dials.

use super::*;

// ── the retry policy, over a scripted wire: nothing sleeps or dials ────────────────────────────

#[test]
fn a_transient_failure_is_retried_on_the_schedule_until_it_succeeds() {
    let ok = RetryAttempt::Response { status: 200, body: vec![1, 2, 3], retry_after: None };
    let mut wire =
        ScriptWire::new(vec![status(503), RetryAttempt::Failed("network: reset".into()), ok]);
    assert_eq!(get_with_retries(&mut wire, "u").unwrap(), Some(vec![1, 2, 3]));
    assert_eq!((wire.attempts, wire.waits), (3, vec![secs(2), secs(5)]));
}

#[test]
fn a_url_that_keeps_failing_waits_out_the_schedule_and_reports_the_last_failure() {
    let mut wire = ScriptWire::new((0..5).map(|_| status(503)).collect());
    let err = get_with_retries(&mut wire, "u").unwrap_err();
    let last = RefusalFxcmArchiveFile::Status { status: 503 }.to_string();
    let gave_up = RefusalFxcmArchiveFile::GaveUp { last, retries: 4 };
    assert_eq!(err, RefusalFxcmHistory::File { url: "u".to_string(), why: gave_up });
    assert_eq!(wire.waits, vec![secs(2), secs(5), secs(15), secs(45)]);
}

#[test]
fn a_404_is_never_retried_and_another_status_fails_at_once() {
    let mut wire = ScriptWire::new(vec![status(404)]);
    assert_eq!(get_with_retries(&mut wire, "u").unwrap(), None);
    assert_eq!((wire.attempts, wire.waits.len()), (1, 0));
    let mut wire = ScriptWire::new(vec![status(403)]);
    assert_eq!(
        get_with_retries(&mut wire, "u").unwrap_err(),
        RefusalFxcmHistory::File {
            url: "u".to_string(),
            why: RefusalFxcmArchiveFile::Status { status: 403 },
        }
    );
    assert_eq!(wire.attempts, 1);
}

#[test]
fn a_retry_after_lengthens_a_wait_but_is_capped_and_never_shortens_one() {
    let after =
        |s| RetryAttempt::Response { status: 429, body: Vec::new(), retry_after: Some(secs(s)) };
    let ok = RetryAttempt::Response { status: 200, body: vec![9], retry_after: None };
    let mut wire = ScriptWire::new(vec![after(25), after(3600), after(1), ok]);
    assert_eq!(get_with_retries(&mut wire, "u").unwrap(), Some(vec![9]));
    assert_eq!(wire.waits, vec![secs(25), secs(60), secs(15)]);
}
