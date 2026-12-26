//! The `sent` line `trade account remove-symbol` prints (`UNADMIT_SENT`).
use super::UNADMIT_SENT;

/// Honest, like the account state line: not `accepted`, and it says where the engine's verdict is read.
#[test]
fn the_unadmit_line_says_sent_and_where_the_engines_verdict_is() {
    assert!(!UNADMIT_SENT.contains("accepted"), "{UNADMIT_SENT}");
    assert!(UNADMIT_SENT.starts_with("sent"), "{UNADMIT_SENT}");
    assert!(UNADMIT_SENT.contains("recent events") && UNADMIT_SENT.contains("REFUSED"));
}
