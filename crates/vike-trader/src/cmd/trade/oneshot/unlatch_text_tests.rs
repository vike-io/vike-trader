//! The `sent` line `trade strategy reset-budget` prints (`UNLATCH_SENT`).
use super::UNLATCH_SENT;

/// Honest, like the unadmit line: not `accepted`, and it says where the core's verdict and the new base are read.
#[test]
fn the_unlatch_line_says_sent_and_where_the_cores_verdict_is() {
    assert!(!UNLATCH_SENT.contains("accepted"), "{UNLATCH_SENT}");
    assert!(UNLATCH_SENT.starts_with("sent"), "{UNLATCH_SENT}");
    assert!(UNLATCH_SENT.contains("recent events") && UNLATCH_SENT.contains("REFUSED"));
    assert!(UNLATCH_SENT.contains("new loss base"), "{UNLATCH_SENT}");
}
